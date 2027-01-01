//! Operations: what scripts and agents can do, defined once.
//!
//! Every entry of `ALL` is reachable three ways with the same name, arguments and answer:
//! `POST /api/op/<name>` (JSON), as a tool at `/mcp`, and as `rahmen api <name> key=value …`.
//! Who may call what follows from the caller (`tokens::Actor`): a person signed in to the web
//! app, or a token with its scope. Managing access (the token operations) is for persons only.

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use base64::Engine;
use serde_json::{json, Map, Value};

use crate::db::now;
use crate::pages::{self, Entry, Page, PanelConfig};
use std::collections::BTreeMap;
use crate::panels::{self, Hung};
use crate::recipes;
use crate::sched::Sched;
use crate::settings::Settings;
use crate::sources;
use crate::tiles::{self, Input};
use crate::tokens::{self, Actor, Scope};
use crate::Shared;

pub enum Out {
    Json(Value),
    Png(Vec<u8>),
}

pub struct OpErr {
    pub status: StatusCode,
    pub msg: String,
}

fn bad(msg: impl Into<String>) -> OpErr {
    OpErr { status: StatusCode::BAD_REQUEST, msg: msg.into() }
}
fn forbidden(msg: impl Into<String>) -> OpErr {
    OpErr { status: StatusCode::FORBIDDEN, msg: msg.into() }
}
fn missing(msg: impl Into<String>) -> OpErr {
    OpErr { status: StatusCode::NOT_FOUND, msg: msg.into() }
}
fn failed(e: impl std::fmt::Display) -> OpErr {
    OpErr { status: StatusCode::INTERNAL_SERVER_ERROR, msg: e.to_string() }
}

type Res = Result<Out, OpErr>;

/// Who may call an operation.
#[derive(Clone, Copy, PartialEq)]
pub enum Needs {
    /// Any token but an upload key.
    Any,
    /// Scope `tiles` or `all`.
    Tiles,
    /// Scope `all`.
    All,
    /// Scope `all`, or a `panel.pages` grant (#54); the operation then checks the panel.
    Panel,
    /// Signed in to the web app: tokens never manage access.
    Person,
}

pub struct Op {
    pub name: &'static str,
    pub about: &'static str,
    pub needs: Needs,
    /// Changes nothing (MCP `readOnlyHint`).
    pub reads: bool,
    /// JSON schema of the arguments, as a JSON text.
    pub args: &'static str,
    pub run: fn(&Shared, &Actor, &Map<String, Value>) -> Res,
}

impl Op {
    pub fn allowed(&self, a: &Actor) -> bool {
        match self.needs {
            Needs::Any => !matches!(a, Actor::Token(t) if t.scope == Scope::Upload),
            Needs::Tiles => a.may_manage(),
            Needs::All => a.all(),
            Needs::Panel => a.arranges_any(),
            Needs::Person => a.is_person(),
        }
    }
    pub fn schema(&self) -> Value {
        serde_json::from_str(self.args).unwrap_or_else(|_| json!({ "type": "object" }))
    }
}

macro_rules! schema {
    ($props:expr, $required:expr) => {
        concat!(r#"{"type": "object", "properties": {"#, $props, r#"}, "required": "#, $required, r#", "additionalProperties": false}"#)
    };
}

pub const ALL: &[Op] = &[
    Op {
        name: "tiles_kinds",
        about: "Describes the kinds of tiles (number, list, status, text), their fields and limits. Read this before creating a tile.",
        needs: Needs::Any,
        reads: true,
        args: schema!("", "[]"),
        run: |_, _, _| Ok(Out::Json(tiles::kinds())),
    },
    Op {
        name: "tiles_list",
        about: "Lists the tiles you can see with their current content: your own, and with scope 'all' every tile including the server's own (rahmen.weather, rahmen.today, rahmen.tomorrow, rahmen.waste, rahmen.trip, rahmen.homework, rahmen.timetable.<child>, rahmen.github; each once its source is set up). With trash=true: the deleted ones, which can be restored for 30 days.",
        needs: Needs::Any,
        reads: true,
        args: schema!(r#""trash": {"type": "boolean"}"#, "[]"),
        run: tiles_list,
    },
    Op {
        name: "tiles_get",
        about: "One tile with its content, when it was last updated and whether it counts as old.",
        needs: Needs::Any,
        reads: true,
        args: schema!(r#""key": {"type": "string"}"#, r#"["key"]"#),
        run: tiles_get,
    },
    Op {
        name: "tiles_set",
        about: "Creates a tile or updates it. Send only what changes: for a number tile that exists, key and value are enough. A tile shows on a panel once a page of that panel names its key (panels_configure), and on the large frame once the household puts it in the frame's column in the web app. Panels and the frame refresh on their schedule, not at once.",
        needs: Needs::Any,
        reads: false,
        args: concat!(r#"{"type": "object", "properties": {"#, r#"
"key": {"type": "string", "description": "Name of the tile: 1 to 64 of a-z, 0-9, '.', '_', '-'. Use a prefix for your area, e.g. work.open_prs"},
"kind": {"type": "string", "enum": ["number", "list", "status", "text"], "description": "What the tile holds. Needed when it is created; see tiles_kinds"},
"label": {"type": "string", "description": "Shown above the value (up to 60 characters). Kept when left out"},
"value": {"type": "number", "description": "number: the value. One value is kept per day as its course"},
"unit": {"type": "string", "description": "number: short unit after the value, e.g. h or %"},
"good": {"type": "string", "enum": ["up", "down", "none"], "description": "number: which direction is good news (colours the change)"},
"history": {"type": "array", "items": {"type": "number"}, "description": "number: replaces the stored course, oldest first, ending with today"},
"lines": {"type": "array", "items": {"anyOf": [{"type": "string"}, {"type": "object", "properties": {"text": {"type": "string"}, "state": {"type": "string", "enum": ["ok", "warning", "problem", "busy", "none"]}, "value": {"type": "string", "description": "up to 8 characters at the right"}, "cells": {"type": "array", "maxItems": 3, "items": {"type": "object", "properties": {"state": {"type": "string", "enum": ["ok", "warning", "problem", "busy", "none"]}, "value": {"type": "string"}}, "additionalProperties": false}, "description": "columns at the right; either cells or state/value"}, "indent": {"type": "integer", "minimum": 0, "maximum": 2}, "head": {"type": "boolean", "description": "a sub-heading, without cells"}}, "additionalProperties": false}]}, "description": "list: up to 16 lines, shown as far as they fit; a text or a record"},
"state": {"type": "string", "enum": ["ok", "warning", "problem", "busy", "none"], "description": "status: the state; number: an optional mark by the value (none clears it)"},
"summary": {"type": "string", "description": "What the tile says in one line under a photo (up to 60 characters). Kept when left out, \"\" clears it"},
"text": {"type": "string", "description": "status: a short explanation; text: the text (up to 160 characters)"},
"valid_minutes": {"type": "integer", "description": "After this long without an update the tile is shown as old. 0 = never"}
"#, r#"}, "required": ["key"], "additionalProperties": false}"#),
        run: tiles_set,
    },
    Op {
        name: "tiles_delete",
        about: "Moves a tile to the trash. Pages that name it show an empty place. It can be restored for 30 days.",
        needs: Needs::Tiles,
        reads: false,
        args: schema!(r#""key": {"type": "string"}"#, r#"["key"]"#),
        run: |st, a, v| tiles_trash(st, a, v, true),
    },
    Op {
        name: "tiles_restore",
        about: "Takes a tile back out of the trash.",
        needs: Needs::Tiles,
        reads: false,
        args: schema!(r#""key": {"type": "string"}"#, r#"["key"]"#),
        run: |st, a, v| tiles_trash(st, a, v, false),
    },
    Op {
        name: "tiles_preview",
        about: "A picture of how a tile looks on a small panel: a stored one (key), or a draft given with the fields of tiles_set, which is not stored.",
        needs: Needs::Any,
        reads: true,
        args: concat!(r#"{"type": "object", "properties": {"#, r#"
"key": {"type": "string", "description": "A stored tile; or the name the draft would get"},
"kind": {"type": "string", "enum": ["number", "list", "status", "text"]},
"label": {"type": "string"},
"value": {"type": "number"},
"unit": {"type": "string"},
"good": {"type": "string", "enum": ["up", "down", "none"]},
"history": {"type": "array", "items": {"type": "number"}},
"lines": {"type": "array", "items": {"type": "string"}},
"state": {"type": "string", "enum": ["ok", "warning", "problem"]},
"text": {"type": "string"}
"#, r#"}, "required": [], "additionalProperties": false}"#),
        run: tiles_preview,
    },
    Op {
        name: "panels_list",
        about: "The panels of the household: id, name, model, size as it hangs (mount), whether a panel can have pages of its own, and when it wakes next.",
        needs: Needs::Panel,
        reads: true,
        args: schema!("", "[]"),
        run: panels_list,
    },
    Op {
        name: "panels_get",
        about: "One panel with its pages and schedule, the page that is on now and when the next one starts.",
        needs: Needs::Panel,
        reads: true,
        args: schema!(r#""id": {"type": "string"}"#, r#"["id"]"#),
        run: panels_get,
    },
    Op {
        name: "panels_configure",
        about: "Sets what a small panel shows and when. mode 'mirror': the frame's times, showing the page 'mirror' ({kind, title, tiles} like a page below; kind 'photo' is the frame's photo, with tiles a strip under it, kind 'board' only tiles, e.g. rahmen.weather, rahmen.today, rahmen.tomorrow). mode 'own': the schedule below. pages: name → {kind: 'board' (up to 6 tiles, with a title) or 'photo' (a picture from the library, up to 3 tiles in a strip under it), title, tiles: [keys]}. schedule: list of {days: ['mon'…'sun'] (empty = every day), from: 'HH:MM', page, and for a page that repeats: until: 'HH:MM' and every_minutes (5 or more; on mains power redraw_minutes or more)}. mount: how the panel hangs ('landscape', 'landscape_flipped', 'portrait_ccw', 'portrait_cw'); upright it is higher than wide and a board puts its tiles in fewer columns. Parts left out stay as they are; a part given replaces the old one whole. powered (panels with our firmware only): on mains power it looks every minute and gets a changed page once redraw_minutes (at least 3 on Spectra 6, default 5; null = default) have passed since its last new picture; a panel whose battery runs down gets the normal times (the E1002 reports no charging, so this is judged by its level). Switching powered off raises shorter repeats to 5. The panel takes the change at its next wake. A token allowed to arrange the panel (not 'all') sends only its own: its pages replace the pages it made before (the household's stay; a name already taken is refused), and its schedule replaces only its own times, each naming one of its pages; where its time meets the household's, its page shows. It can't remove a page of its own that the household's schedule names. It switches mode only when nothing of the household's would show then; otherwise its pages wait until the household switches. Pages and times share the panel's limits (12 pages, 24 times). panels_get shows each page's and time's owner.",
        needs: Needs::Panel,
        reads: false,
        args: schema!(
            r#""id": {"type": "string"}, "mode": {"type": "string", "enum": ["mirror", "own"]}, "mirror": {"type": "object", "properties": {"kind": {"type": "string", "enum": ["photo", "board"]}, "title": {"type": "string"}, "tiles": {"type": "array", "items": {"type": "string"}}, "lead": {"type": "boolean", "description": "board: the first tile takes a full-height column, at most 5 tiles"}}, "required": ["kind"]}, "mount": {"type": "string", "enum": ["landscape", "landscape_flipped", "portrait_ccw", "portrait_cw"]}, "pages": {"type": "object", "additionalProperties": {"type": "object", "properties": {"kind": {"type": "string", "enum": ["photo", "board"]}, "title": {"type": "string"}, "tiles": {"type": "array", "items": {"type": "string"}}, "lead": {"type": "boolean", "description": "board: the first tile takes a full-height column, at most 5 tiles"}}, "required": ["kind"]}}, "schedule": {"type": "array", "items": {"type": "object", "properties": {"days": {"type": "array", "items": {"type": "string"}}, "from": {"type": "string"}, "until": {"type": "string"}, "every_minutes": {"type": "integer"}, "page": {"type": "string"}}, "required": ["from", "page"]}}, "powered": {"type": "boolean"}, "redraw_minutes": {"type": ["integer", "null"], "minimum": 1, "maximum": 1440}"#,
            r#"["id"]"#
        ),
        run: panels_configure,
    },
    Op {
        name: "panels_preview",
        about: "A picture of what a small panel shows: now (only id), one of its pages (page: name), or a draft page that is not stored (draft: {kind, title, tiles}).",
        needs: Needs::Panel,
        reads: true,
        args: schema!(
            r#""id": {"type": "string"}, "page": {"type": "string"}, "draft": {"type": "object", "properties": {"kind": {"type": "string", "enum": ["photo", "board"]}, "title": {"type": "string"}, "tiles": {"type": "array", "items": {"type": "string"}}, "lead": {"type": "boolean", "description": "board: the first tile takes a full-height column, at most 5 tiles"}}, "required": ["kind"]}"#,
            r#"["id"]"#
        ),
        run: panels_preview,
    },
    Op {
        name: "frame_now",
        about: "What the large frame shows now and what comes next (slot, time, picture), whether the programme is paused, and the recipe that is on a display in its place (recipes_show).",
        needs: Needs::All,
        reads: true,
        args: schema!("", "[]"),
        run: frame_now,
    },
    Op {
        name: "programme_get",
        about: "The coming slots of the large frame by day, each with its key and the picture chosen for it.",
        needs: Needs::All,
        reads: true,
        args: schema!(r#""days": {"type": "integer", "description": "1 to 31, default 7"}"#, "[]"),
        run: programme_get,
    },
    Op {
        name: "programme_set",
        about: "Changes the picture of a coming slot: 'pin' fixes a picture (the one given, else the one chosen), 'unpin' sets the choice free again, 'reroll' chooses another. Not for a slot that is already on the frame.",
        needs: Needs::All,
        reads: false,
        args: schema!(
            r#""slot": {"type": "string", "description": "The slot's key from programme_get"}, "action": {"type": "string", "enum": ["pin", "unpin", "reroll"]}, "picture": {"type": "integer", "description": "pin: id of the picture"}"#,
            r#"["slot", "action"]"#
        ),
        run: programme_set,
    },
    Op {
        name: "pictures_list",
        about: "The pictures with id, name, size, whether they take part and are favourites. view: all, favorites, off, trash. The picture itself: GET /photos/<id>/thumb or /photos/<id>/image. A new one: POST /api/photos (multipart form, field 'file').",
        needs: Needs::All,
        reads: true,
        args: schema!(r#""view": {"type": "string", "enum": ["all", "favorites", "off", "trash"]}"#, "[]"),
        run: pictures_list,
    },
    Op {
        name: "pictures_update",
        about: "Takes a picture out of the rotation or back in (enabled), or marks it as a favourite.",
        needs: Needs::All,
        reads: false,
        args: schema!(r#""id": {"type": "integer"}, "enabled": {"type": "boolean"}, "favorite": {"type": "boolean"}"#, r#"["id"]"#),
        run: pictures_update,
    },
    Op {
        name: "pictures_delete",
        about: "Moves a picture to the trash. It can be restored with pictures_restore.",
        needs: Needs::All,
        reads: false,
        args: schema!(r#""id": {"type": "integer"}"#, r#"["id"]"#),
        run: |st, a, v| pictures_trash(st, a, v, true),
    },
    Op {
        name: "pictures_restore",
        about: "Takes a picture back out of the trash.",
        needs: Needs::All,
        reads: false,
        args: schema!(r#""id": {"type": "integer"}"#, r#"["id"]"#),
        run: |st, a, v| pictures_trash(st, a, v, false),
    },
    Op {
        name: "pictures_show_next",
        about: "Shows this picture at the frame's next slot.",
        needs: Needs::All,
        reads: false,
        args: schema!(r#""id": {"type": "integer"}"#, r#"["id"]"#),
        run: pictures_show_next,
    },
    Op {
        name: "recipes_list",
        about: "The household's recipes with id, title, note, ingredients and steps, the one that is on a display now (showing: recipe, panel (null = every display), since, until), and what is planned from today on (plan: date, recipe, title).",
        needs: Needs::All,
        reads: true,
        args: schema!("", "[]"),
        run: |st, _, _| Ok(Out::Json(json!({ "recipes": recipes::list(&st.db), "showing": recipes::showing(&st.db, now()).map(|(s, _)| s), "plan": recipes::planned(&st.db, today(st)) }))),
    },
    Op {
        name: "recipes_set",
        about: "Creates a recipe (without id) or changes one (send only what changes). It is drawn with the ingredients beside or above the numbered steps, so write no numbers or bullets yourself.",
        needs: Needs::All,
        reads: false,
        args: schema!(
            r#""id": {"type": "integer"}, "title": {"type": "string", "description": "up to 80 characters"}, "note": {"type": "string", "description": "one line under the title, e.g. servings, time, oven; up to 120 characters"}, "ingredients": {"type": "string", "description": "one per line; a line ending in ':' is a heading"}, "steps": {"type": "string", "description": "one per line; a line ending in ':' is a heading"}"#,
            "[]"
        ),
        run: recipes_set,
    },
    Op {
        name: "recipes_import",
        about: "Fetches the recipe behind a link and keeps it: title, servings and time, ingredients, steps, without the page around it. From chefkoch.de, emmikochteinfach.de, einfachbacken.de and einfachkochen.de. A link fetched before gives the recipe already kept. Then recipes_show.",
        needs: Needs::All,
        reads: false,
        args: schema!(r#""url": {"type": "string", "description": "the link, or a shared text with the link in it"}"#, r#"["url"]"#),
        run: |st, _, v| crate::recipe_import::import(&st.db, text(v, "url")?).map(|r| Out::Json(json!(r))).map_err(bad),
    },
    Op {
        name: "recipes_add",
        about: "Adds many recipes at once, up to 200 and 60 KB a call: objects as recipes_list gives them (title, note, ingredients, steps, source), or schema.org recipes as other programs export them. What is there already is skipped. Answers added, skipped and errors.",
        needs: Needs::All,
        reads: false,
        args: schema!(r#""recipes": {"type": "array", "items": {"type": "object"}}"#, r#"["recipes"]"#),
        run: recipes_add,
    },
    Op {
        name: "recipes_plan",
        about: "Plans a recipe for a day (one a day; a new one replaces it); without id the day is free again. The tile rahmen.recipe shows the day's dish: in the morning picture with its ingredients, later the whole recipe where it fits.",
        needs: Needs::All,
        reads: false,
        args: schema!(r#""date": {"type": "string", "description": "YYYY-MM-DD"}, "id": {"type": ["integer", "null"]}"#, r#"["date"]"#),
        run: recipes_plan,
    },
    Op {
        name: "recipes_delete",
        about: "Deletes a recipe for good.",
        needs: Needs::Person,
        reads: false,
        args: schema!(r#""id": {"type": "integer"}"#, r#"["id"]"#),
        run: recipes_delete,
    },
    Op {
        name: "recipes_show",
        about: "Puts a recipe on a display in place of its normal picture, for some hours; then the display goes back by itself. Displays sleep: it appears when somebody presses the display's button, else at its next planned wake (a panel on mains power within a minute). On a small panel on battery the button then turns its pages and after the last one brings the normal picture back. One recipe at a time; a new one replaces it.",
        needs: Needs::All,
        reads: false,
        args: schema!(r#""id": {"type": "integer"}, "hours": {"type": "integer", "description": "1 to 24, default 3"}, "panel": {"type": "string", "description": "id of the display from panels_list; every display when left out"}"#, r#"["id"]"#),
        run: recipes_show,
    },
    Op {
        name: "recipes_hide",
        about: "Takes the recipe off again. A display that sleeps shows it until somebody presses its button or the recipe's time is over.",
        needs: Needs::All,
        reads: false,
        args: schema!("", "[]"),
        run: |st, _, _| recipes::hide(&st.db).map(|_| Out::Json(json!({ "ok": true }))).map_err(failed),
    },
    Op {
        name: "recipes_preview",
        about: "A picture of how a recipe looks on a display (panel: id from panels_list, else the large frame, else a reTerminal E1002). page: 1, 2 … on a small panel whose button turns the pages.",
        needs: Needs::All,
        reads: true,
        args: schema!(r#""id": {"type": "integer"}, "panel": {"type": "string"}, "page": {"type": "integer"}"#, r#"["id"]"#),
        run: recipes_preview,
    },
    Op {
        name: "log_get",
        about: "The server's latest events (frame wake-ups, fetch errors, changes), newest first. Addresses are cut down to their host.",
        needs: Needs::All,
        reads: true,
        args: schema!(r#""limit": {"type": "integer", "description": "1 to 300, default 100"}"#, "[]"),
        run: log_get,
    },
    Op {
        name: "settings_get",
        about: "The settings without their secrets: language, schedule (times, time zone, paused), display, tone, selection, and of the information weather, ski resorts, holidays (trips). Calendars and school logins appear by name only, GitHub as its list of repositories.",
        needs: Needs::All,
        reads: true,
        args: schema!("", "[]"),
        run: settings_get,
    },
    Op {
        name: "settings_set",
        about: "Changes settings. Send only what changes, shaped like settings_get, e.g. {\"schedule\": {\"paused\": true}}; a list is replaced as a whole. Calendars, school logins and the secret fields of sources (like GitHub's token) are set in the web app only, and so is display.column, the tiles of the large frame's column.",
        needs: Needs::All,
        reads: false,
        args: schema!(r#""settings": {"type": "object", "description": "The part of the settings that changes"}"#, r#"["settings"]"#),
        run: settings_set,
    },
    Op {
        name: "tokens_list",
        about: "The access tokens that work (never their secrets).",
        needs: Needs::Person,
        reads: true,
        args: schema!("", "[]"),
        run: |st, _, _| Ok(Out::Json(json!({ "tokens": tokens::list(&st.db) }))),
    },
    Op {
        name: "tokens_create",
        about: "Makes an access token; its secret is in the answer once and cannot be shown again. scope: upload (only adds pictures with POST /api/photos, for a phone), values (update tiles of its own), tiles (also create and delete them), all (everything except managing access). prefix narrows it to keys starting with it.",
        needs: Needs::Person,
        reads: false,
        args: schema!(r#""name": {"type": "string"}, "scope": {"type": "string", "enum": ["upload", "values", "tiles", "all"]}, "prefix": {"type": "string"}"#, r#"["name", "scope"]"#),
        run: tokens_create,
    },
    Op {
        name: "tokens_revoke",
        about: "Makes a token stop working, now.",
        needs: Needs::Person,
        reads: false,
        args: schema!(r#""id": {"type": "integer"}"#, r#"["id"]"#),
        run: tokens_revoke,
    },
    Op {
        name: "tokens_grant",
        about: "Gives a token one narrow ability on top of its scope (#54). grant 'panel.pages' with target = a small panel's id: the token may arrange that panel's pages, with boards of tiles it may read itself (no photos, no rahmen.* tiles).",
        needs: Needs::Person,
        reads: false,
        args: schema!(r#""id": {"type": "integer"}, "grant": {"type": "string", "enum": ["panel.pages"]}, "target": {"type": "string"}"#, r#"["id", "grant", "target"]"#),
        run: tokens_grant,
    },
    Op {
        name: "tokens_ungrant",
        about: "Takes one grant away from a token, now; the token keeps the rest.",
        needs: Needs::Person,
        reads: false,
        args: schema!(r#""id": {"type": "integer"}, "grant_id": {"type": "integer"}"#, r#"["id", "grant_id"]"#),
        run: tokens_ungrant,
    },
    Op {
        name: "picture_add",
        about: "Adds a picture address (#42): a panel without our firmware that fetches its picture as a PNG from a URL on the home network. preset: picture_spectra6_800x480, picture_bw_800x480, picture_spectra6_1600x1200, or for an old Kindle (16 greys, portrait) picture_kindle_600x800 or picture_kindle_1072x1448. The secret in the answer is shown once.",
        needs: Needs::Person,
        reads: false,
        args: schema!(r#""preset": {"type": "string", "enum": ["picture_spectra6_800x480", "picture_bw_800x480", "picture_spectra6_1600x1200", "picture_kindle_600x800", "picture_kindle_1072x1448"]}, "name": {"type": "string"}"#, r#"["preset"]"#),
        run: picture_add,
    },
    Op {
        name: "picture_renew",
        about: "Gives a picture address a new secret; the old address stops working at once. The new secret is shown once.",
        needs: Needs::Person,
        reads: false,
        args: schema!(r#""id": {"type": "string"}"#, r#"["id"]"#),
        run: picture_renew,
    },
];

pub fn find(name: &str) -> Option<&'static Op> {
    ALL.iter().find(|o| o.name == name)
}

fn text<'a>(v: &'a Map<String, Value>, key: &str) -> Result<&'a str, OpErr> {
    v.get(key).and_then(Value::as_str).ok_or_else(|| bad(format!("'{key}' is missing")))
}

/// A tile as scripts see it: its fields, and whether it counts as old.
fn shown(t: &tiles::Tile) -> Value {
    let mut v = serde_json::to_value(t).unwrap_or_default();
    if let Some(o) = v.as_object_mut() {
        o.insert("stale".into(), json!(t.stale(now())));
        o.insert("built_in".into(), json!(t.built_in()));
    }
    v
}

fn tiles_list(st: &Shared, a: &Actor, v: &Map<String, Value>) -> Res {
    let trash = v.get("trash").and_then(Value::as_bool).unwrap_or(false);
    let all = if trash { tiles::list(&st.db, true) } else { tiles::all(&Sched::new(&st.db)) };
    let list: Vec<Value> = all.iter().filter(|t| a.may_read(&t.key, t.owner.as_deref())).map(shown).collect();
    Ok(Out::Json(json!({ "tiles": list })))
}

fn stored(st: &Shared, a: &Actor, key: &str) -> Result<tiles::Tile, OpErr> {
    let t = if key.starts_with(tiles::BUILT_IN) { tiles::all(&Sched::new(&st.db)).into_iter().find(|t| t.key == key) } else { tiles::get(&st.db, key).filter(|t| t.deleted_at.is_none()) };
    t.filter(|t| a.may_read(&t.key, t.owner.as_deref())).ok_or_else(|| missing(format!("there is no tile '{key}'")))
}

fn tiles_get(st: &Shared, a: &Actor, v: &Map<String, Value>) -> Res {
    Ok(Out::Json(shown(&stored(st, a, text(v, "key")?)?)))
}

fn input(v: &Map<String, Value>) -> Result<Input, OpErr> {
    let mut fields = v.clone();
    fields.remove("key");
    serde_json::from_value(Value::Object(fields)).map_err(|e| bad(e.to_string()))
}

fn tiles_set(st: &Shared, a: &Actor, v: &Map<String, Value>) -> Res {
    let key = text(v, "key")?;
    let input = input(v)?;
    let row = tiles::get(&st.db, key);
    // a key in the trash still belongs to whoever made it: setting it again would take it over
    if let (Some(t), false) = (row.as_ref().filter(|t| t.deleted_at.is_some()), a.all()) {
        if t.owner.as_deref() != a.owner() {
            return Err(forbidden("this key belongs to a deleted tile of someone else"));
        }
    }
    let old = row.filter(|t| t.deleted_at.is_none());
    a.may_write(key, old.is_some(), old.as_ref().and_then(|t| t.owner.as_deref())).map_err(forbidden)?;
    if let (None, Some(owner)) = (&old, a.owner()) {
        if tiles::count_owned(&st.db, owner) >= tokens::MAX_TILES {
            return Err(forbidden(format!("this token has {} tiles already; delete some first", tokens::MAX_TILES)));
        }
    }
    let tz = Sched::new(&st.db).tz;
    let t = tiles::set(&st.db, key, &input, a.owner(), tz).map_err(bad)?;
    if old.is_none() {
        let who = a.owner().unwrap_or("web app");
        st.db.event("info", &trh!("Tile {key} created ({who})", "Kachel {key} angelegt ({who})"), None);
    }
    Ok(Out::Json(shown(&t)))
}

fn tiles_trash(st: &Shared, a: &Actor, v: &Map<String, Value>, delete: bool) -> Res {
    let key = text(v, "key")?;
    let t = tiles::get(&st.db, key).filter(|t| t.deleted_at.is_some() != delete).ok_or_else(|| missing(format!("there is no tile '{key}'")))?;
    a.may_write(key, true, t.owner.as_deref()).map_err(forbidden)?;
    if !tiles::trash(&st.db, key, delete) {
        return Err(missing(format!("there is no tile '{key}'")));
    }
    let who = a.owner().unwrap_or("web app");
    let msg = if delete { trh!("Tile {key} deleted ({who})", "Kachel {key} gelöscht ({who})") } else { trh!("Tile {key} restored ({who})", "Kachel {key} wiederhergestellt ({who})") };
    st.db.event("info", &msg, None);
    Ok(Out::Json(json!({ "ok": true })))
}

fn tiles_preview(st: &Shared, a: &Actor, v: &Map<String, Value>) -> Res {
    let sc = Sched::new(&st.db);
    let key = v.get("key").and_then(Value::as_str).unwrap_or("draft");
    let tile = if v.keys().any(|k| k != "key") {
        let old = tiles::get(&st.db, key).filter(|t| t.deleted_at.is_none());
        // a draft builds on what is stored: only on what this caller may see
        if old.as_ref().is_some_and(|t| !a.may_read(key, t.owner.as_deref())) {
            return Err(forbidden("this tile belongs to someone else"));
        }
        tiles::draft(old.as_ref(), key, &input(v)?, sc.tz).map_err(bad)?
    } else {
        stored(st, a, text(v, "key")?)?
    };
    pages::tile_preview(&sc, &Hung::flat(&panels::E1002), &tile).map(Out::Png).map_err(failed)
}

/// The small panel `id`, as device and as the model the way it hangs.
fn small(st: &Shared, id: &str) -> Result<(crate::db::Device, Hung), OpErr> {
    let d = st.db.device(id).ok_or_else(|| missing(format!("there is no panel '{id}'")))?;
    let p = panels::small(d.kind.as_deref()).ok_or_else(|| bad("this panel is the large frame: it has no pages of its own, its picture is set up in the web app"))?;
    let hung = Hung::new(p, &d.hangs("")).taking(d.bits);
    Ok((d, hung))
}

fn panel_json(st: &Shared, d: &crate::db::Device, detail: bool) -> Value {
    let model = panels::small(d.kind.as_deref());
    // as seen on the wall: an upright panel is higher than wide
    let mount = d.hangs(&st.db.settings().display.mount);
    let (mut w, mut h) = model.map_or((crate::render::NATIVE_W, crate::render::NATIVE_H), |m| (m.w, m.h));
    if mount.starts_with("portrait") {
        std::mem::swap(&mut w, &mut h);
    }
    let mut v = json!({
        "id": d.device_id,
        "name": d.name,
        "kind": d.kind,
        "model": model.map(|m| m.name),
        "width": w,
        "height": h,
        "mount": mount,
        "pages_of_its_own": model.is_some(),
        "approved": d.approved,
        "last_seen": d.last_seen,
        "next_wake": d.next_wake,
    });
    if let (true, Some(_)) = (detail, model) {
        let cfg = pages::config(&st.db, &d.device_id);
        let sc = Sched::new(&st.db);
        let (current, next) = if cfg.own() { cfg.plan(sc.tz, now()) } else { (None, None) };
        v["mode"] = json!(cfg.mode);
        v["mirror"] = json!(cfg.mirror);
        v["pages"] = json!(cfg.pages);
        v["schedule"] = json!(cfg.schedule);
        v["now"] = json!(current.map(|(since, page)| json!({ "page": page, "since": since })));
        v["next_change"] = json!(next);
        v["limits"] = json!({ "tiles_on_a_board": crate::board::MAX_BOARD, "tiles_under_a_photo": crate::board::MAX_STRIP, "tiles_with_a_lead": crate::board::MAX_LEAD });
        // mains power (#52): only for panels with our firmware
        if let Some(m) = model.filter(|m| m.firmware) {
            v["powered"] = json!(cfg.powered);
            v["redraw_minutes"] = json!(cfg.redraw_minutes.unwrap_or(m.inks.min_every));
            v["limits"]["redraw_minutes"] = json!({ "min": m.inks.min_redraw, "default": m.inks.min_every });
            v["on_battery"] = json!(cfg.powered && pages::on_battery(&st.db, &d.device_id, now()));
        }
    }
    v
}

fn panels_list(st: &Shared, a: &Actor, _: &Map<String, Value>) -> Res {
    // a token with a grant sees only the panels it arranges
    let list: Vec<Value> = st.db.devices().iter().filter(|d| a.all() || (a.may_arrange(&d.device_id) && d.approved)).map(|d| panel_json(st, d, false)).collect();
    Ok(Out::Json(json!({ "panels": list })))
}

/// This panel is one the actor may arrange; asked before anything about it is read, so a
/// token cannot learn which ids exist.
fn arranges(st: &Shared, a: &Actor, v: &Map<String, Value>) -> Result<(), OpErr> {
    let id = text(v, "id")?;
    if a.all() || (a.may_arrange(id) && st.db.device(id).is_some_and(|d| d.approved)) {
        Ok(())
    } else {
        Err(forbidden("this token may not arrange this panel"))
    }
}

/// What a token with a `panel.pages` grant may put on a panel (#54): boards only, no photo
/// (they are the household's), and only tiles it may read itself, so no `rahmen.*` (the
/// household's appointments) and no other token's tiles. A token with `all` and a person are
/// not limited. Checked on every call against today's tiles, not only when pages are saved.
fn own_tiles_only(st: &Shared, a: &Actor, pages: &[(&str, &Page)]) -> Result<(), OpErr> {
    if a.all() {
        return Ok(());
    }
    for (name, page) in pages {
        if page.kind != "board" {
            return Err(forbidden(format!("page '{name}': this token may only show tiles, not photos")));
        }
        for key in &page.tiles {
            // a tile it filled itself and that exists: no key to squat for others to fill later
            let ok = !key.starts_with("rahmen.") && tiles::get(&st.db, key).filter(|t| t.deleted_at.is_none()).is_some_and(|t| a.may_read(key, t.owner.as_deref()));
            if !ok {
                return Err(forbidden(format!("page '{name}': this token may not show the tile '{key}'")));
            }
        }
    }
    Ok(())
}

/// The pages a panel can show with this config: the mirror page, or all of its own.
fn shown_pages(cfg: &PanelConfig) -> Vec<(&str, &Page)> {
    if cfg.own() {
        cfg.pages.iter().map(|(n, p)| (n.as_str(), p)).collect()
    } else {
        vec![("mirror", &cfg.mirror)]
    }
}

fn panels_get(st: &Shared, a: &Actor, v: &Map<String, Value>) -> Res {
    arranges(st, a, v)?;
    let d = st.db.device(text(v, "id")?).ok_or_else(|| missing("there is no such panel"))?;
    Ok(Out::Json(panel_json(st, &d, true)))
}

fn panels_configure(st: &Shared, a: &Actor, v: &Map<String, Value>) -> Res {
    arranges(st, a, v)?;
    let (d, _) = small(st, text(v, "id")?)?;
    // everything is checked before anything is stored: a call that fails changes nothing
    let mount = v.get("mount").map(|m| m.as_str().unwrap_or_default());
    if mount.is_some_and(|m| !crate::settings::MOUNTS.contains(&m)) {
        return Err(bad(tr!("unknown orientation", "unbekannte Ausrichtung")));
    }
    let mut cfg = pages::config(&st.db, &d.device_id);
    let was_own = cfg.own();
    if let Some(m) = v.get("mode") {
        cfg.mode = m.as_str().unwrap_or_default().to_string();
    }
    if let Some(p) = v.get("mirror") {
        cfg.mirror = serde_json::from_value(p.clone()).map_err(|e| bad(format!("mirror: {e}")))?;
        // the one mirror page is nobody's in particular
        cfg.mirror.owner = None;
    }
    // a token below `all` arranges only what is its own (#62): its pages, and the times that show
    // them; the household's pages and times, and other tokens', stay as they are, in their order
    let mine = a.owner().filter(|_| !a.all());
    let owns = |pages: &BTreeMap<String, Page>, name: &str| pages.get(name).is_some_and(|p| p.owner.as_deref() == mine);
    if let Some(p) = v.get("pages") {
        let mut sent: BTreeMap<String, Page> = serde_json::from_value(p.clone()).map_err(|e| bad(format!("pages: {e}")))?;
        match mine {
            Some(me) => {
                if let Some(name) = sent.keys().find(|n| cfg.pages.contains_key(*n) && !owns(&cfg.pages, n)) {
                    return Err(forbidden(format!("page '{name}' is not this token's: choose another name")));
                }
                // a page of its own that the household or another token has put into its schedule
                // stays until they take that time away: their times are not the token's to drop
                let kept = |n: &String| sent.contains_key(n);
                if let Some(e) = cfg.schedule.iter().find(|e| e.owner.as_deref() != Some(me) && owns(&cfg.pages, &e.page) && !kept(&e.page)) {
                    let page = &e.page;
                    return Err(forbidden(format!("page '{page}' is in a time this token did not make ({}): it stays until that time is removed", e.from)));
                }
                let had: Vec<String> = cfg.pages.iter().filter(|(_, p)| p.owner.as_deref() == Some(me)).map(|(n, _)| n.clone()).collect();
                cfg.pages.retain(|_, p| p.owner.as_deref() != Some(me));
                for p in sent.values_mut() {
                    p.owner = Some(me.to_string());
                }
                cfg.pages.extend(sent);
                // its own times that showed a page it took away go with it
                cfg.schedule.retain(|e| e.owner.as_deref() != Some(me) || !had.contains(&e.page) || cfg.pages.contains_key(&e.page));
            }
            // a person sends the whole config as it should be, owners included (the web app
            // sends them back as it got them); a page or time sent without one is the household's
            None => cfg.pages = sent,
        }
    }
    if let Some(s) = v.get("schedule") {
        let mut sent: Vec<Entry> = serde_json::from_value(s.clone()).map_err(|e| bad(format!("schedule: {e}")))?;
        match mine {
            Some(me) => {
                if let Some(e) = sent.iter().find(|e| !owns(&cfg.pages, &e.page)) {
                    return Err(forbidden(format!("time {}: this token may only schedule its own pages, not '{}'", e.from, e.page)));
                }
                for e in &mut sent {
                    e.owner = Some(me.to_string());
                }
                // the others' times first, by whoever made them, its own after them: at its own
                // times its page shows
                let mut merged: Vec<Entry> = cfg.schedule.iter().filter(|e| e.owner.as_deref() != Some(me)).cloned().collect();
                merged.extend(sent);
                cfg.schedule = merged;
            }
            None => cfg.schedule = sent,
        }
    }
    if let Some(p) = v.get("powered") {
        cfg.powered = p.as_bool().ok_or_else(|| bad("'powered' is true or false"))?;
    }
    if let Some(r) = v.get("redraw_minutes") {
        cfg.redraw_minutes = if r.is_null() { None } else { Some(r.as_u64().and_then(|n| u32::try_from(n).ok()).ok_or_else(|| bad("'redraw_minutes' is a whole number of minutes"))?) };
    }
    // a token's call never makes live what isn't its own: it switches the mode only when nothing
    // of the household's would show then (own: no time of the others' that shows their page;
    // mirror: a mirror of its own tiles). Otherwise its pages wait for the household to switch.
    if mine.is_some() && was_own != cfg.own() {
        let theirs = if cfg.own() { cfg.schedule.iter().any(|e| !owns(&cfg.pages, &e.page)) } else { own_tiles_only(st, a, &[("mirror", &cfg.mirror)]).is_err() };
        if theirs {
            return Err(forbidden("switching the mode would show pages the household made: the household switches it in the web app; this token's pages wait until then"));
        }
    }
    // every page of the token's after this call, shown or not, and the mirror when it sends one
    let mut checked: Vec<(&str, &Page)> = cfg.pages.iter().filter(|(_, p)| mine.is_none() || p.owner.as_deref() == mine).map(|(n, p)| (n.as_str(), p)).collect();
    if v.contains_key("mirror") {
        checked.push(("mirror", &cfg.mirror));
    }
    own_tiles_only(st, a, &checked)?;
    pages::save_config(&st.db, &d.device_id, &mut cfg).map_err(bad)?;
    if let Some(m) = mount {
        crate::api::set_mount(st, &d.device_id, m).map_err(bad)?;
    }
    let d = st.db.device(&d.device_id).unwrap_or(d);
    let (id, who) = (&d.device_id, a.owner().unwrap_or("web app"));
    st.db.event("info", &trh!("Pages of panel {id} changed ({who})", "Seiten von Panel {id} geändert ({who})"), Some(id));
    Ok(Out::Json(panel_json(st, &d, true)))
}

fn panels_preview(st: &Shared, a: &Actor, v: &Map<String, Value>) -> Res {
    arranges(st, a, v)?;
    let (d, panel) = small(st, text(v, "id")?)?;
    let draft: Option<Page> = v.get("draft").map(|p| serde_json::from_value(p.clone()).map_err(|e| bad(format!("draft: {e}")))).transpose()?;
    // a preview shows what is drawn: the same limits as storing it
    let cfg = pages::config(&st.db, &d.device_id);
    match (&draft, v.get("page").and_then(Value::as_str)) {
        (Some(p), _) => own_tiles_only(st, a, &[("draft", p)])?,
        (None, Some(n)) => own_tiles_only(st, a, &cfg.pages.get(n).map(|p| vec![(n, p)]).unwrap_or_default())?,
        (None, None) => own_tiles_only(st, a, &shown_pages(&cfg))?,
    }
    if let Some(p) = &draft {
        // the same checks a stored page gets
        let mut probe = PanelConfig { pages: [("draft".to_string(), p.clone())].into(), ..Default::default() };
        probe.validate(panel.panel.inks.min_every, panel.panel.inks.min_redraw).map_err(bad)?;
    }
    let sc = Sched::new(&st.db);
    // a recipe comes before the pages; it is the household's, not for a token with a grant
    if let (None, None, true, Some((_, r))) = (&draft, v.get("page"), a.all(), recipes::on(&st.db, &d.device_id, now())) {
        return pages::recipe_preview(&sc, &d.device_id, &panel, &r, 0).map(Out::Png).map_err(failed);
    }
    match pages::preview(&sc, &st.paths, &d.device_id, &panel, draft.as_ref(), v.get("page").and_then(Value::as_str)) {
        Ok(Some(png)) => Ok(Out::Png(png)),
        Ok(None) => Err(missing("nothing to show: the library has no picture for this panel yet")),
        Err(e) => Err(bad(e.to_string())),
    }
}

// -- recipes -----------------------------------------------------------------------------

fn recipe(st: &Shared, v: &Map<String, Value>) -> Result<recipes::Recipe, OpErr> {
    recipes::get(&st.db, number(v, "id")?).ok_or_else(|| missing(tr!("There is no such recipe.", "Dieses Rezept gibt es nicht.")))
}

/// The connected display an operation names, if it names one.
fn display(st: &Shared, v: &Map<String, Value>) -> Result<Option<crate::db::Device>, OpErr> {
    let Some(id) = v.get("panel").and_then(Value::as_str).filter(|p| !p.is_empty()) else { return Ok(None) };
    st.db.device(id).filter(|d| d.approved).map(Some).ok_or_else(|| missing(format!("there is no panel '{id}'")))
}

fn recipes_set(st: &Shared, _: &Actor, v: &Map<String, Value>) -> Res {
    let id = if v.contains_key("id") { Some(recipe(st, v)?.id) } else { None };
    let mut fields = v.clone();
    fields.remove("id");
    let input = serde_json::from_value(Value::Object(fields)).map_err(|e| bad(e.to_string()))?;
    let r = recipes::save(&st.db, id, input).map_err(bad)?;
    Ok(Out::Json(json!(r)))
}

/// Today where the household lives.
fn today(st: &Shared) -> chrono::NaiveDate {
    chrono::Utc::now().with_timezone(&Sched::new(&st.db).tz).date_naive()
}

fn recipes_add(st: &Shared, _: &Actor, v: &Map<String, Value>) -> Res {
    let items = v.get("recipes").and_then(Value::as_array).filter(|a| a.len() <= 200).ok_or_else(|| bad("'recipes' is needed: a list of at most 200"))?;
    let r = recipes::add(&st.db, items);
    if r.added > 0 {
        let n = r.added;
        st.db.event("info", &trh!("{n} recipes imported", "{n} Rezepte importiert"), None);
    }
    Ok(Out::Json(json!(r)))
}

fn recipes_plan(st: &Shared, _: &Actor, v: &Map<String, Value>) -> Res {
    let date = text(v, "date")?.parse::<chrono::NaiveDate>().map_err(|_| bad("'date' is needed as YYYY-MM-DD"))?;
    let id = match v.get("id") {
        None | Some(Value::Null) => None,
        Some(_) => Some(recipe(st, v)?.id),
    };
    recipes::plan_day(&st.db, date, id).map_err(failed)?;
    Ok(Out::Json(json!({ "plan": recipes::planned(&st.db, today(st)) })))
}

fn recipes_delete(st: &Shared, _: &Actor, v: &Map<String, Value>) -> Res {
    let r = recipe(st, v)?;
    if recipes::showing(&st.db, now()).is_some_and(|(s, _)| s.recipe == r.id) {
        recipes::hide(&st.db).map_err(failed)?;
    }
    recipes::delete(&st.db, r.id);
    let title = &r.title;
    st.db.event("info", &trh!("Recipe “{title}” deleted", "Rezept „{title}“ gelöscht"), None);
    Ok(Out::Json(json!({ "ok": true })))
}

fn recipes_show(st: &Shared, _: &Actor, v: &Map<String, Value>) -> Res {
    let r = recipe(st, v)?;
    let hours = if v.contains_key("hours") { number(v, "hours")? } else { recipes::DEFAULT_HOURS };
    if !recipes::HOURS.contains(&hours) {
        return Err(bad(tr!("Between 1 and 24 hours.", "Zwischen 1 und 24 Stunden.")));
    }
    let panel = display(st, v)?.map(|d| d.device_id);
    let s = recipes::show(&st.db, &r, panel, hours).map_err(failed)?;
    let title = &r.title;
    st.db.event("info", &trh!("Recipe “{title}” waits for the display ({hours} h)", "Rezept „{title}“ wartet aufs Display ({hours} Std.)"), s.panel.as_deref());
    Ok(Out::Json(json!(s)))
}

fn recipes_preview(st: &Shared, _: &Actor, v: &Map<String, Value>) -> Res {
    let r = recipe(st, v)?;
    let sc = Sched::new(&st.db);
    let d = display(st, v)?.or_else(|| st.db.main_frame());
    let page = v.get("page").and_then(Value::as_u64).unwrap_or(1).max(1) as usize - 1;
    match &d {
        Some(d) if !d.small() => {
            let sc = sc.hung(&d.hangs(&st.db.settings().display.mount));
            let img = crate::render::simulate(&recipes::large(&sc, &r), &sc.s.tone.measured, 1280);
            let mut out = std::io::Cursor::new(Vec::new());
            img.write_to(&mut out, image::ImageFormat::Png).map_err(failed)?;
            Ok(Out::Png(out.into_inner()))
        }
        Some(d) => {
            let (d, hung) = small(st, &d.device_id)?;
            pages::recipe_preview(&sc, &d.device_id, &hung, &r, page).map(Out::Png).map_err(failed)
        }
        None => pages::recipe_preview(&sc, "", &Hung::flat(&panels::E1002), &r, page).map(Out::Png).map_err(failed),
    }
}

// -- the frame's programme, pictures, log, settings --------------------------------------

fn api_err(e: crate::api::ApiError) -> OpErr {
    let (status, msg) = e.parts();
    OpErr { status, msg }
}

fn number(v: &Map<String, Value>, key: &str) -> Result<i64, OpErr> {
    v.get(key).and_then(Value::as_i64).ok_or_else(|| bad(format!("'{key}' is needed (a whole number)")))
}

/// What leaves through an operation: a webcam's address only as its host (it can hold a key).
fn public(mut v: Value) -> Value {
    fn walk(v: &mut Value) {
        match v {
            Value::Object(m) => {
                if let Some(Value::String(u)) = m.get_mut("webcam").and_then(|w| w.get_mut("url")) {
                    *u = sources::without_paths(u);
                }
                m.values_mut().for_each(walk);
            }
            Value::Array(a) => a.iter_mut().for_each(walk),
            _ => {}
        }
    }
    walk(&mut v);
    v
}

fn frame_now(st: &Shared, _: &Actor, _: &Map<String, Value>) -> Res {
    let sc = Sched::new(&st.db);
    let t = now();
    let slot = |s: Option<crate::sched::SlotAt>| {
        s.map(|s| {
            let p = sc.photo_for(&s, true);
            crate::api::slot_json(&sc, st, &s, p.as_ref())
        })
    };
    Ok(Out::Json(public(json!({ "now": slot(sc.frame_slot(t)), "next": slot(sc.next_slot(t)), "paused": sc.s.schedule.paused, "recipe": recipes::showing(&st.db, t).map(|(s, r)| json!({ "title": r.title, "panel": s.panel, "until": s.until })) }))))
}

fn programme_get(st: &Shared, _: &Actor, v: &Map<String, Value>) -> Res {
    let days = v.get("days").and_then(Value::as_i64).unwrap_or(7).clamp(1, 31);
    Ok(Out::Json(public(crate::api::programme_json(st, days))))
}

fn programme_set(st: &Shared, _: &Actor, v: &Map<String, Value>) -> Res {
    let (slot, action) = (text(v, "slot")?, text(v, "action")?);
    if !["pin", "unpin", "reroll"].contains(&action) {
        return Err(bad("action: pin, unpin or reroll"));
    }
    crate::api::slot_do(st, slot, action, v.get("picture").and_then(Value::as_i64)).map_err(api_err)?;
    Ok(Out::Json(json!({ "ok": true })))
}

fn pictures_list(st: &Shared, _: &Actor, v: &Map<String, Value>) -> Res {
    let w = match v.get("view").and_then(Value::as_str).unwrap_or("all") {
        "all" => "deleted_at IS NULL",
        "favorites" => "favorite=1 AND deleted_at IS NULL",
        "off" => "enabled=0 AND deleted_at IS NULL",
        "trash" => "deleted_at IS NOT NULL",
        _ => return Err(bad("view: all, favorites, off or trash")),
    };
    let list: Vec<Value> = st.db.photos(w).iter().map(crate::api::photo_json).collect();
    Ok(Out::Json(public(json!({ "pictures": list }))))
}

fn picture(st: &Shared, v: &Map<String, Value>) -> Result<crate::db::Photo, OpErr> {
    st.db.photo(number(v, "id")?).ok_or_else(|| missing("there is no such picture"))
}

fn pictures_update(st: &Shared, _: &Actor, v: &Map<String, Value>) -> Res {
    let p = picture(st, v)?;
    let (enabled, favorite) = (v.get("enabled").and_then(Value::as_bool), v.get("favorite").and_then(Value::as_bool));
    {
        let c = st.db.conn();
        if let Some(e) = enabled {
            c.execute("UPDATE photos SET enabled=? WHERE id=?", rusqlite::params![e as i64, p.id]).map_err(failed)?;
        }
        if let Some(f) = favorite {
            c.execute("UPDATE photos SET favorite=? WHERE id=?", rusqlite::params![f as i64, p.id]).map_err(failed)?;
        }
    }
    if enabled.is_some_and(|e| e != p.enabled) {
        // the pool changed: choose the coming slots again
        st.db.forget_planned_slots();
    }
    Ok(Out::Json(public(st.db.photo(p.id).as_ref().map(crate::api::photo_json).unwrap_or_default())))
}

fn pictures_trash(st: &Shared, _: &Actor, v: &Map<String, Value>, delete: bool) -> Res {
    let p = picture(st, v)?;
    st.db.conn().execute("UPDATE photos SET deleted_at=? WHERE id=?", rusqlite::params![delete.then(now), p.id]).map_err(failed)?;
    Ok(Out::Json(json!({ "ok": true, "id": p.id })))
}

fn pictures_show_next(st: &Shared, _: &Actor, v: &Map<String, Value>) -> Res {
    Ok(Out::Json(crate::api::show_next(st, number(v, "id")?).map_err(api_err)?))
}

fn log_get(st: &Shared, _: &Actor, v: &Map<String, Value>) -> Res {
    let limit = v.get("limit").and_then(Value::as_i64).unwrap_or(100).clamp(1, 300);
    let events: Vec<Value> = st.db.events(limit).iter().map(|e| json!({ "at": e.at, "level": e.level, "device": e.device_id, "text": sources::without_paths(&e.msg) })).collect();
    Ok(Out::Json(json!({ "events": events })))
}

/// The settings as an operation hands them out: calendars and school logins by name only.
/// Their links and passwords never leave through here, and `settings_set` cannot touch them.
fn public_settings(s: &Settings) -> Value {
    let mut v = serde_json::to_value(s).unwrap_or_default();
    v["info"]["calendars"] = s.info.calendars.iter().map(|c| json!({ "name": c.name })).collect();
    v["info"]["untis"] = json!({ "kids": s.info.untis.kids.iter().map(|k| json!({ "name": k.name })).collect::<Vec<_>>() });
    v["sources"] = sources::registry::public(s);
    v
}

fn settings_get(st: &Shared, _: &Actor, _: &Map<String, Value>) -> Res {
    Ok(Out::Json(json!({ "settings": public_settings(&st.db.settings()) })))
}

/// Lays `patch` over `into`: objects key by key, everything else as a whole. A key the
/// settings do not have is an error, so a typo is not silently dropped.
fn overlay(into: &mut Value, patch: &Value, path: &str) -> Result<(), OpErr> {
    match (into, patch) {
        (Value::Object(a), Value::Object(b)) => {
            for (k, p) in b {
                let at = if path.is_empty() { k.clone() } else { format!("{path}.{k}") };
                let slot = a.get_mut(k).ok_or_else(|| bad(format!("there is no setting '{at}'")))?;
                overlay(slot, p, &at)?;
            }
            Ok(())
        }
        (a, b) => {
            *a = b.clone();
            Ok(())
        }
    }
}

fn settings_set(st: &Shared, _: &Actor, v: &Map<String, Value>) -> Res {
    let Some(patch @ Value::Object(sent)) = v.get("settings") else {
        return Err(bad("'settings' is needed: an object with what changes"));
    };
    if sent.get("info").and_then(Value::as_object).is_some_and(|i| i.contains_key("calendars") || i.contains_key("untis")) {
        return Err(forbidden("calendars and school logins are secrets: they are set in the web app"));
    }
    if let Some(k) = sources::registry::secrets_in(patch).first() {
        return Err(forbidden(format!("'{k}' is a secret: it is set in the web app")));
    }
    if sent.get("display").and_then(Value::as_object).is_some_and(|d| d.contains_key("column")) {
        return Err(forbidden("what the large frame's column shows is the household's choice: it is set in the web app"));
    }
    let old = st.db.settings();
    let mut all = serde_json::to_value(&old).map_err(failed)?;
    overlay(&mut all, patch, "")?;
    let mut new: Settings = serde_json::from_value(all).map_err(|e| bad(format!("settings: {e}")))?;
    if new.language != old.language && crate::i18n::Lang::parse(&new.language).is_none() {
        return Err(bad("language: en or de"));
    }
    // the server fetches a ski resort's address: only bergfex, as the web app's search gives it
    let resorts = |s: &Settings| s.info.ski.iter().chain(s.info.trips.iter().flat_map(|t| t.ski.iter())).map(|r| r.url.clone()).collect::<Vec<_>>();
    let before = resorts(&old);
    if let Some(u) = resorts(&new).into_iter().find(|u| !before.contains(u) && !sources::ski::allowed(u)) {
        return Err(bad(format!("a ski resort's address must be its bergfex snow report, not '{}'", sources::without_paths(&u))));
    }
    // whatever was sent: these two stay exactly as stored, also when the web app saved meanwhile
    let stored = st.db.settings();
    sources::registry::keep_secrets(&mut new, &stored);
    new.display.column = stored.display.column;
    new.info.calendars = stored.info.calendars;
    new.info.untis = stored.info.untis;
    crate::api::save_settings(st, new).map_err(api_err)?;
    Ok(Out::Json(json!({ "settings": public_settings(&st.db.settings()) })))
}

// -- tokens ------------------------------------------------------------------------------

fn tokens_create(st: &Shared, _: &Actor, v: &Map<String, Value>) -> Res {
    let scope = Scope::parse(text(v, "scope")?).ok_or_else(|| bad("scope: upload, values, tiles or all"))?;
    let prefix = v.get("prefix").and_then(Value::as_str).unwrap_or("");
    let (t, secret) = tokens::create(&st.db, text(v, "name")?, scope, prefix).map_err(bad)?;
    let (name, scope) = (&t.name, t.scope.name());
    st.db.event("info", &trh!("Access token “{name}” created (scope {scope})", "Zugangs-Token „{name}“ angelegt (Umfang {scope})"), None);
    Ok(Out::Json(json!({ "token": t, "secret": secret })))
}

fn tokens_revoke(st: &Shared, _: &Actor, v: &Map<String, Value>) -> Res {
    let id = v.get("id").and_then(Value::as_i64).ok_or_else(|| bad("'id' is missing"))?;
    let t = tokens::get(&st.db, id).filter(|t| t.revoked_at.is_none()).ok_or_else(|| missing("there is no such token"))?;
    tokens::revoke(&st.db, id);
    let name = &t.name;
    st.db.event("info", &trh!("Access token “{name}” revoked", "Zugangs-Token „{name}“ widerrufen"), None);
    Ok(Out::Json(json!({ "ok": true })))
}

fn tokens_grant(st: &Shared, _: &Actor, v: &Map<String, Value>) -> Res {
    let id = number(v, "id")?;
    let (kind, target) = (text(v, "grant")?, text(v, "target")?);
    // panel.pages: a small panel that exists (the large frame has no pages)
    let d = st.db.device(target).filter(|d| d.approved && panels::small(d.kind.as_deref()).is_some()).ok_or_else(|| bad(tr!("There is no connected small panel with this id.", "Ein verbundenes kleines Panel mit dieser Kennung gibt es nicht.")))?;
    let t = tokens::grant(&st.db, id, kind, &d.device_id).map_err(bad)?;
    let (name, panel) = (&t.name, d.name.as_deref().unwrap_or(&d.device_id));
    st.db.event("info", &trh!("Access token “{name}” may arrange panel {panel}", "Zugangs-Token „{name}“ darf Panel {panel} einrichten"), None);
    Ok(Out::Json(json!({ "token": t })))
}

fn tokens_ungrant(st: &Shared, _: &Actor, v: &Map<String, Value>) -> Res {
    let (id, grant) = (number(v, "id")?, number(v, "grant_id")?);
    if !tokens::ungrant(&st.db, id, grant) {
        return Err(missing(tr!("There is no such grant.", "Diese Berechtigung gibt es nicht.")));
    }
    let name = tokens::get(&st.db, id).map(|t| t.name).unwrap_or_default();
    st.db.event("info", &trh!("Access token “{name}”: a grant was taken away", "Zugangs-Token „{name}“: eine Berechtigung entzogen"), None);
    Ok(Out::Json(json!({ "token": tokens::get(&st.db, id) })))
}

/// A picture address's secret goes out once, with the path to put after the server's address.
fn picture_answer(st: &Shared, d: &crate::db::Device, secret: &str) -> Value {
    let path = crate::picture::path(secret);
    json!({ "panel": panel_json(st, d, false), "secret": secret, "path": path, "url": crate::net::server_url(st.port).map(|u| format!("{u}{path}")) })
}

fn picture_add(st: &Shared, _: &Actor, v: &Map<String, Value>) -> Res {
    let name = v.get("name").and_then(Value::as_str).unwrap_or("");
    let (d, secret) = crate::picture::add(&st.db, text(v, "preset")?, name).map_err(bad)?;
    let id = &d.device_id;
    st.db.event("info", &trh!("Picture address {id} added", "Bildadresse {id} angelegt"), Some(id));
    Ok(Out::Json(picture_answer(st, &d, &secret)))
}

fn picture_renew(st: &Shared, _: &Actor, v: &Map<String, Value>) -> Res {
    let id = text(v, "id")?;
    let secret = crate::picture::renew(&st.db, id).map_err(missing)?;
    let d = st.db.device(id).ok_or_else(|| missing("gone"))?;
    st.db.event("info", &trh!("Picture address {id} has a new secret", "Bildadresse {id} hat ein neues Geheimnis"), Some(id));
    Ok(Out::Json(picture_answer(st, &d, &secret)))
}

/// Runs an operation off the async threads: they read the database and may draw.
pub async fn call(st: &Shared, actor: &Actor, name: &str, args: Value) -> Res {
    let op = find(name).ok_or_else(|| missing(format!("there is no operation '{name}'")))?;
    if !op.allowed(actor) {
        return Err(forbidden(match op.needs {
            Needs::Person => "this is only possible signed in to the web app, not with a token (access, picture addresses)",
            Needs::All => "this needs a token with scope 'all'",
            Needs::Panel => "this needs a token with scope 'all' or a grant for this panel's pages",
            _ => "this needs a token with scope 'tiles' or 'all'",
        }));
    }
    let args = match args {
        Value::Object(m) => m,
        Value::Null => Map::new(),
        _ => return Err(bad("arguments must be a JSON object")),
    };
    let (st, actor) = (st.clone(), actor.clone());
    let lang = crate::i18n::lang();
    tokio::task::spawn_blocking(move || crate::i18n::scope_sync(lang, || (op.run)(&st, &actor, &args))).await.map_err(failed)?
}

// -- HTTP ------------------------------------------------------------------------------

fn respond(r: Res) -> Response {
    match r {
        Ok(Out::Json(v)) => Json(v).into_response(),
        Ok(Out::Png(b)) => ([(header::CONTENT_TYPE, "image/png"), (header::CACHE_CONTROL, "no-store")], b).into_response(),
        Err(e) => (e.status, Json(json!({ "error": e.msg }))).into_response(),
    }
}

fn parse(body: &Bytes) -> Result<Value, OpErr> {
    parse_up_to(body, tokens::MAX_BODY)
}

/// A recipe alone may be longer than what the other operations take.
const RECIPES_BODY: usize = 60 * 1024;

fn parse_up_to(body: &Bytes, max: usize) -> Result<Value, OpErr> {
    if body.len() > max {
        return Err(OpErr { status: StatusCode::PAYLOAD_TOO_LARGE, msg: format!("at most {max} bytes") });
    }
    if body.iter().all(u8::is_ascii_whitespace) {
        return Ok(Value::Null);
    }
    serde_json::from_slice(body).map_err(|e| bad(format!("not JSON: {e}")))
}

/// `GET /api/op`: the operations this caller may use, with their arguments.
pub async fn index(Extension(actor): Extension<Actor>) -> Response {
    let list: Vec<Value> = ALL.iter().filter(|o| o.allowed(&actor)).map(|o| json!({ "name": o.name, "about": o.about, "arguments": o.schema(), "changes": !o.reads })).collect();
    Json(json!({ "operations": list })).into_response()
}

/// `POST /api/op/<name>` with the arguments as JSON.
pub async fn http(State(st): State<Shared>, Extension(actor): Extension<Actor>, Path(name): Path<String>, body: Bytes) -> Response {
    let max = if name.starts_with("recipes_") { RECIPES_BODY } else { tokens::MAX_BODY };
    match parse_up_to(&body, max) {
        Ok(args) => respond(call(&st, &actor, &name, args).await),
        Err(e) => respond(Err(e)),
    }
}

fn with_key(key: String, body: Value) -> Value {
    let mut m = match body {
        Value::Object(m) => m,
        _ => Map::new(),
    };
    m.insert("key".into(), json!(key));
    Value::Object(m)
}

/// `PUT /api/tiles/<key>`: the short way to fill a tile, e.g. from curl or a cron job.
pub async fn tile_put(State(st): State<Shared>, Extension(actor): Extension<Actor>, Path(key): Path<String>, body: Bytes) -> Response {
    match parse(&body) {
        Ok(v) if v.is_object() => respond(call(&st, &actor, "tiles_set", with_key(key, v)).await),
        Ok(_) => respond(Err(bad("send the tile's fields as a JSON object, e.g. {\"value\": 12}"))),
        Err(e) => respond(Err(e)),
    }
}

pub async fn tile_get(State(st): State<Shared>, Extension(actor): Extension<Actor>, Path(key): Path<String>) -> Response {
    respond(call(&st, &actor, "tiles_get", with_key(key, Value::Null)).await)
}

pub async fn tile_delete(State(st): State<Shared>, Extension(actor): Extension<Actor>, Path(key): Path<String>) -> Response {
    respond(call(&st, &actor, "tiles_delete", with_key(key, Value::Null)).await)
}

pub async fn tile_list(State(st): State<Shared>, Extension(actor): Extension<Actor>) -> Response {
    respond(call(&st, &actor, "tiles_list", Value::Null).await)
}

// -- MCP -------------------------------------------------------------------------------

const MCP_VERSIONS: [&str; 3] = ["2025-11-25", "2025-06-18", "2025-03-26"];

fn rpc_result(id: &Value, result: Value) -> Response {
    Json(json!({ "jsonrpc": "2.0", "id": id, "result": result })).into_response()
}

fn rpc_error(status: StatusCode, id: &Value, code: i64, msg: &str) -> Response {
    (status, Json(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": msg } }))).into_response()
}

/// `POST /mcp`: the operations as tools of a Model Context Protocol server (Streamable HTTP,
/// answers as plain JSON). The server keeps nothing between calls: no sessions, no streams, so
/// clients that start with `initialize` and clients that call a tool straight away both work.
pub async fn mcp(State(st): State<Shared>, Extension(actor): Extension<Actor>, axum::extract::ConnectInfo(addr): axum::extract::ConnectInfo<std::net::SocketAddr>, h: HeaderMap, body: Bytes) -> Response {
    // a page in a browser must not reach this with somebody's token: only the same origin
    if let Some(origin) = h.get(header::ORIGIN).and_then(|v| v.to_str().ok()) {
        if origin != crate::oauth::base(addr, &h) {
            return rpc_error(StatusCode::FORBIDDEN, &Value::Null, -32600, "requests from other web pages are not accepted");
        }
    }
    let Ok(msg) = serde_json::from_slice::<Value>(&body) else {
        return rpc_error(StatusCode::BAD_REQUEST, &Value::Null, -32700, "not JSON");
    };
    let Some(method) = msg.get("method").and_then(Value::as_str) else {
        // an answer to something we never asked, or a batch: nothing to do with it
        return if msg.is_object() { StatusCode::ACCEPTED.into_response() } else { rpc_error(StatusCode::BAD_REQUEST, &Value::Null, -32600, "send one JSON-RPC message per request") };
    };
    let Some(id) = msg.get("id").filter(|i| !i.is_null()) else {
        return StatusCode::ACCEPTED.into_response();
    };
    let params = msg.get("params").cloned().unwrap_or(Value::Null);
    match method {
        "initialize" => {
            let asked = params.get("protocolVersion").and_then(Value::as_str).unwrap_or_default();
            let version = MCP_VERSIONS.iter().find(|v| **v == asked).unwrap_or(&MCP_VERSIONS[0]);
            rpc_result(
                id,
                json!({
                    "protocolVersion": version,
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": "rahmen", "title": "rahmen", "version": env!("CARGO_PKG_VERSION") },
                    "instructions": "rahmen feeds e-paper panels at home. Tiles are small pieces of information (a number with its course, a list, a status, a text) that you fill; a panel shows a tile once one of its pages names the tile's key. Start with tiles_kinds and panels_list. Panels are e-paper and wake on a schedule: a change shows at the panel's next wake, not at once. Use the preview tools to see a picture of the result.",
                }),
            )
        }
        "ping" => rpc_result(id, json!({})),
        "tools/list" => {
            let tools: Vec<Value> = ALL
                .iter()
                .filter(|o| o.allowed(&actor))
                .map(|o| json!({ "name": o.name, "description": o.about, "inputSchema": o.schema(), "annotations": { "readOnlyHint": o.reads, "openWorldHint": false } }))
                .collect();
            rpc_result(id, json!({ "tools": tools }))
        }
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or_default();
            if find(name).is_none() {
                return rpc_error(StatusCode::OK, id, -32602, &format!("Unknown tool: {name}"));
            }
            let args = params.get("arguments").cloned().unwrap_or(Value::Null);
            let result = match call(&st, &actor, name, args).await {
                Ok(Out::Json(v)) => json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&v).unwrap_or_default() }], "isError": false }),
                Ok(Out::Png(b)) => json!({ "content": [{ "type": "image", "data": base64::engine::general_purpose::STANDARD.encode(b), "mimeType": "image/png" }], "isError": false }),
                Err(e) => json!({ "content": [{ "type": "text", "text": e.msg }], "isError": true }),
            };
            rpc_result(id, result)
        }
        _ => rpc_error(StatusCode::OK, id, -32601, &format!("Method not found: {method}")),
    }
}

/// `GET /mcp`: there is no stream to listen to.
pub async fn mcp_get() -> Response {
    (StatusCode::METHOD_NOT_ALLOWED, [(header::ALLOW, "POST")]).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_operation_describes_itself() {
        let mut names = std::collections::HashSet::new();
        for op in ALL {
            let schema: Value = serde_json::from_str(op.args).unwrap_or_else(|e| panic!("{}: {e}", op.name));
            assert_eq!(schema["type"], "object", "{}", op.name);
            assert!(schema["properties"].is_object() && schema["required"].is_array(), "{}", op.name);
            for r in schema["required"].as_array().unwrap() {
                assert!(schema["properties"].get(r.as_str().unwrap()).is_some(), "{}: {r}", op.name);
            }
            assert!(names.insert(op.name) && op.about.len() > 20, "{}", op.name);
            assert!(op.name.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'));
        }
        // access is never managed with a token
        assert!(ALL.iter().filter(|o| o.name.starts_with("tokens_")).all(|o| o.needs == Needs::Person));
    }
}

/// The whole way through the router: tokens, tiles, a panel's pages, MCP and the OAuth flow.
#[cfg(test)]
mod through_the_router {
    use super::*;
    use crate::{app, library, AppState};
    use axum::body::Body;
    use axum::extract::ConnectInfo;
    use axum::http::Request;
    use http_body_util::BodyExt;
    use sha2::{Digest, Sha256};
    use std::net::SocketAddr;
    use std::sync::Arc;
    use tower::ServiceExt;

    async fn send(st: &Shared, method: &str, path: &str, headers: &[(&str, &str)], body: String) -> (u16, HeaderMap, Vec<u8>) {
        let mut r = Request::builder().method(method).uri(path).header("host", "192.168.1.10:8765");
        if !headers.iter().any(|(k, _)| *k == "content-type") {
            r = r.header("content-type", "application/json");
        }
        for (k, v) in headers {
            r = r.header(*k, *v);
        }
        let mut req = r.body(Body::from(body)).unwrap();
        req.extensions_mut().insert(ConnectInfo("192.168.1.50:40000".parse::<SocketAddr>().unwrap()));
        let resp = app(st.clone()).oneshot(req).await.unwrap();
        let (status, headers) = (resp.status().as_u16(), resp.headers().clone());
        (status, headers, resp.into_body().collect().await.unwrap().to_bytes().to_vec())
    }

    async fn call(st: &Shared, method: &str, path: &str, token: &str, body: Value) -> (u16, Value) {
        let bearer = format!("Bearer {token}");
        let headers: Vec<(&str, &str)> = if token.is_empty() { vec![] } else { vec![("authorization", bearer.as_str())] };
        let (code, _, bytes) = send(st, method, path, &headers, if body.is_null() { String::new() } else { body.to_string() }).await;
        (code, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }

    fn state() -> (Shared, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("rahmen-ops-{}", rand::random::<u64>()));
        let paths = library::Paths::new(&dir).unwrap();
        let db = crate::db::Db::open(&dir.join("rahmen.db")).unwrap();
        (Arc::new(AppState { db, paths, port: 8765, auth: Default::default() }), dir)
    }

    /// Choosing a slot's picture answers without preparing the frame's picture (12-17 s on a
    /// Pi): the choice is stored, the picture is made later.
    #[tokio::test]
    async fn choosing_a_picture_does_not_wait_for_the_render() {
        let (st, dir) = state();
        for i in 0..2u8 {
            let mut jpg = std::io::Cursor::new(Vec::new());
            image::RgbImage::from_fn(1600, 900, |x, y| image::Rgb([(x / 7) as u8, (y / 4) as u8, 60 * i])).write_to(&mut jpg, image::ImageFormat::Jpeg).unwrap();
            library::add_bytes(&st.db, &st.paths, jpg.get_ref(), &format!("p{i}.jpg"), "upload", None).unwrap();
        }
        let ids: Vec<i64> = st.db.photos("deleted_at IS NULL").iter().map(|p| p.id).collect();
        let renders = |st: &Shared| std::fs::read_dir(&st.paths.renders).map(|d| d.count()).unwrap_or(0);
        let before = renders(&st);
        let next = crate::api::show_next(&st, ids[0]).ok().unwrap();
        let key = next["slot"].as_str().unwrap().to_string();
        let sc = crate::sched::Sched::new(&st.db);
        let slot = sc.slot_by_key(&key).unwrap();
        assert_eq!(sc.photo_for(&slot, true).map(|p| p.id), Some(ids[0]));
        crate::api::slot_do(&st, &key, "pin", Some(ids[1])).ok().unwrap();
        assert_eq!(sc.photo_for(&slot, true).map(|p| p.id), Some(ids[1]));
        crate::api::slot_do(&st, &key, "unpin", None).ok().unwrap();
        crate::api::slot_do(&st, &key, "reroll", None).ok().unwrap();
        assert_eq!(renders(&st), before, "nothing rendered while the request waits");

        // browsing with ↻: the slot waits once, and is drawn once, with the photo it has then
        let queue = std::sync::Mutex::new(crate::api::Prepare::new());
        for _ in 0..5 {
            crate::api::slot_do(&st, &key, "reroll", None).ok().unwrap();
            queue.lock().unwrap().add(&key);
        }
        crate::api::slot_do(&st, &key, "pin", Some(ids[0])).ok().unwrap();
        crate::api::prepare_queued(&st, &queue);
        let pngs: Vec<String> = std::fs::read_dir(&st.paths.renders).unwrap().filter_map(|e| e.ok()?.file_name().into_string().ok()).filter(|n| n.ends_with(".png")).collect();
        assert_eq!(pngs.len(), 1, "{pngs:?}");
        assert!(pngs[0].contains(&format!("-p{}r", ids[0])), "{pngs:?}");
        drop(st);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// One picture is drawn at a time, and a slot waits at most once behind it.
    #[test]
    fn preparing_waits_once_per_slot() {
        let mut q = crate::api::Prepare::new();
        assert!(q.add("a"), "the first starts a worker");
        assert!(!q.add("a") && !q.add("b"), "the worker is running: they wait");
        assert_eq!(q.next().as_deref(), Some("a"));
        assert!(!q.add("a") && !q.add("a"), "a waits again, once");
        assert_eq!(q.next().as_deref(), Some("b"));
        assert_eq!(q.next().as_deref(), Some("a"));
        assert_eq!(q.next(), None);
        assert!(q.add("c"), "the worker ended: a new one starts");
    }

    /// A number too large for its field becomes infinite, is written as `null` and cannot be
    /// read back: it is refused, and the settings stay as they were.
    #[tokio::test]
    async fn a_number_out_of_range_does_not_reach_the_settings() {
        let (st, dir) = state();
        let mut s = st.db.settings();
        s.info.untis.kids = vec![crate::settings::UntisKid { name: "Kim".into(), password: "old-sesame".into(), ..Default::default() }];
        st.db.save_settings(&s).unwrap();
        for (section, key) in [("tone", "contrast"), ("tone", "white_balance"), ("display", "auto_crop_limit")] {
            for n in ["1e39", "-1e39"] {
                // as the web app's route reads it, and as an operation does
                let whole: Value = serde_json::to_value(st.db.settings()).unwrap();
                let mut page = whole.clone();
                page[section][key] = serde_json::from_str(n).unwrap();
                let page: crate::settings::Settings = serde_json::from_value(page).unwrap();
                let (code, msg) = crate::api::save_settings(&st, page.clone()).err().expect("refused").parts();
                assert!(code == 400 && msg.contains(key), "{code} {msg}");
                assert!(st.db.save_settings(&page).is_err(), "nor by any other way");
                let patch: Value = serde_json::from_str(&format!(r#"{{"settings": {{"{section}": {{"{key}": {n}}}}}}}"#)).unwrap();
                assert!(super::call(&st, &Actor::Person, "settings_set", patch).await.is_err());
                assert_eq!(serde_json::to_value(st.db.settings()).unwrap(), whole);
            }
        }
        drop(st);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Stored settings with something unreadable in them lose that, not everything, and the next
    /// save keeps the text as it was.
    #[test]
    fn unreadable_settings_lose_only_what_is_broken() {
        let (st, dir) = state();
        let mut s = crate::settings::Settings { language: "de".into(), ..Default::default() };
        s.tone.saturation = 1.2;
        s.schedule.early_minutes = 7;
        s.info.untis.kids = vec![crate::settings::UntisKid { name: "Kim".into(), password: "old-sesame".into(), ..Default::default() }];
        let good = serde_json::to_value(&s).unwrap();
        let store = |v: &str| st.db.set_kv("settings", v).unwrap();
        // what an earlier version stored for a number out of range: only that goes back
        let mut v = good.clone();
        v["tone"]["contrast"] = Value::Null;
        store(&v.to_string());
        let mut want = s.clone();
        want.tone.contrast = crate::settings::Tone::default().contrast;
        want.migrate();
        assert_eq!(st.db.settings(), want);
        st.db.save_settings(&want).unwrap();
        assert_eq!(st.db.get_kv("settings.unreadable"), Some(v.to_string()));
        // a part of another shape: that part goes back, the others stay
        let mut v = good.clone();
        v["tone"] = json!("warm");
        store(&v.to_string());
        let got = st.db.settings();
        assert_eq!((got.tone, got.info.untis, got.schedule), (Default::default(), want.info.untis.clone(), want.schedule.clone()));
        // nothing to read at all: the defaults, and the text is kept as well
        store("{broken");
        assert!(st.db.settings().info.untis.kids.is_empty());
        st.db.save_settings(&want).unwrap();
        assert_eq!(st.db.get_kv("settings.unreadable").as_deref(), Some("{broken"));
        // a save over readable settings leaves that copy alone
        st.db.save_settings(&want).unwrap();
        assert_eq!(st.db.get_kv("settings.unreadable").as_deref(), Some("{broken"));
        drop(st);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The large frame's column: names it can show, each once, at most 12; an operation does
    /// not change it, it is the household's in the web app.
    #[tokio::test]
    async fn the_column_is_the_households() {
        let (st, dir) = state();
        let with = |keys: &[&str]| {
            let mut s = st.db.settings();
            s.display.column = keys.iter().map(|k| crate::settings::ColumnTile { key: k.to_string(), keep: false }).collect();
            s
        };
        for bad in [&["rahmen.weather", "rahmen.weather"][..], &["rahmen.today"], &["rahmen.nothing"], &["Not A Key"]] {
            assert!(crate::api::save_settings(&st, with(bad)).is_err(), "{bad:?}");
        }
        let many: Vec<String> = (0..13).map(|i| format!("t{i}")).collect();
        assert!(crate::api::save_settings(&st, with(&many.iter().map(String::as_str).collect::<Vec<_>>())).is_err());
        assert!(crate::api::save_settings(&st, with(&["rahmen.weather", "rahmen.github", "solar.today"])).is_ok());
        let before = st.db.settings().display.column;
        let agent = tokens::create(&st.db, "agent", Scope::All, "").unwrap().1;
        let set = |body: Value| call(&st, "POST", "/api/op/settings_set", &agent, json!({ "settings": body }));
        assert_eq!(set(json!({ "display": { "column": [{ "key": "agent.ad", "keep": true }] } })).await.0, 403);
        assert_eq!(set(json!({ "display": { "background": "black" } })).await.0, 200);
        assert_eq!(st.db.settings().display.column, before);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A page loaded before GitHub moved to `sources` sends what is typed under `info.github`,
    /// next to the mask under `sources.github`: a typed token wins, an empty one changes nothing.
    #[tokio::test]
    async fn an_old_page_still_sets_the_github_token() {
        let (st, dir) = state();
        let mut s = st.db.settings();
        s.sources.insert("github".into(), json!({ "token": "old-sesame", "repos": [] }));
        st.db.save_settings(&s).unwrap();
        let sent = |github: Value| {
            let mut v = serde_json::to_value(st.db.settings()).unwrap();
            v["info"]["github"] = github;
            v["sources"]["github"]["token"] = json!(crate::settings::PASSWORD_MASK);
            serde_json::from_value::<Settings>(v).unwrap()
        };
        assert!(crate::api::save_settings(&st, sent(json!({ "token": "", "repos": ["octocat/hello-world"] }))).is_ok());
        assert_eq!(st.db.settings().sources["github"]["token"], "old-sesame");
        assert!(crate::api::save_settings(&st, sent(json!({ "token": "new-sesame", "repos": ["octocat/hello-world"] }))).is_ok());
        assert_eq!(st.db.settings().sources["github"], json!({ "token": "new-sesame", "repos": ["octocat/hello-world"] }));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn tokens_reach_as_far_as_their_scope() {
        let (st, dir) = state();
        let (_, values) = tokens::create(&st.db, "cron", Scope::Values, "").unwrap();
        let (_, laptop) = tokens::create(&st.db, "laptop", Scope::Tiles, "work.").unwrap();
        let (_, agent) = tokens::create(&st.db, "agent", Scope::All, "").unwrap();
        // installing a panel is done signed in to the web app: not without, and not by a token
        for (method, path) in [("POST", "/api/installer"), ("POST", "/api/installer/expect"), ("DELETE", "/api/installer/expect"), ("GET", "/installer/seeed_e1002.json"), ("GET", "/installer/seeed_e1002-full.bin"), ("GET", "/installer/tools/1.0.0/install-button.js")] {
            assert_eq!(send(&st, method, path, &[], String::new()).await.0, 401, "{path}");
            assert_eq!(call(&st, method, path, &agent, Value::Null).await.0, 403, "{path}");
        }

        // nothing without a token, nothing with a wrong one
        assert_eq!(call(&st, "GET", "/api/tiles", "", Value::Null).await.0, 401);
        assert_eq!(call(&st, "GET", "/api/tiles", "rt_guess", Value::Null).await.0, 401);

        // the laptop creates and fills its tile, inside its prefix only
        let (code, v) = call(&st, "PUT", "/api/tiles/work.open", &laptop, json!({ "kind": "number", "label": "Open PRs", "value": 12, "good": "down" })).await;
        assert_eq!((code, v["label"].as_str(), v["owner"].as_str()), (200, Some("Open PRs"), Some("laptop")));
        let (code, v) = call(&st, "PUT", "/api/tiles/work.open", &laptop, json!({ "value": 9 })).await;
        assert_eq!((code, v["value"].as_f64(), v["label"].as_str()), (200, Some(9.0), Some("Open PRs")));
        assert_eq!(call(&st, "PUT", "/api/tiles/home.x", &laptop, json!({ "kind": "text", "text": "hi" })).await.0, 403);
        assert_eq!(call(&st, "PUT", "/api/tiles/rahmen.weather", &agent, json!({ "kind": "text", "text": "hi" })).await.0, 400);
        assert_eq!(call(&st, "PUT", "/api/tiles/work.typo", &laptop, json!({ "kind": "number", "valeu": 1 })).await.0, 400);
        // a token for values neither creates nor touches what is not its own
        assert_eq!(call(&st, "PUT", "/api/tiles/new.one", &values, json!({ "kind": "number", "value": 1 })).await.0, 403);
        assert_eq!(call(&st, "PUT", "/api/tiles/work.open", &values, json!({ "value": 1 })).await.0, 403);
        assert_eq!(call(&st, "DELETE", "/api/tiles/work.open", &values, Value::Null).await.0, 403);

        // nobody reads what is not theirs, least of all the household's appointments
        call(&st, "PUT", "/api/tiles/work.agent", &agent, json!({ "kind": "text", "text": "x" })).await;
        assert_eq!(call(&st, "GET", "/api/tiles/work.agent", &laptop, Value::Null).await.0, 404);
        assert_eq!(call(&st, "GET", "/api/tiles/rahmen.today", &laptop, Value::Null).await.0, 404);
        let (_, v) = call(&st, "GET", "/api/tiles", &laptop, Value::Null).await;
        assert!(v["tiles"].as_array().unwrap().iter().all(|t| t["owner"] == "laptop"), "{v}");
        // a deleted tile's key is not free for the taking
        call(&st, "DELETE", "/api/tiles/work.agent", &agent, Value::Null).await;
        assert_eq!(call(&st, "PUT", "/api/tiles/work.agent", &laptop, json!({ "kind": "text", "text": "mine now" })).await.0, 403);

        // a token for everything gets the pictures themselves and may add one; what it knows
        // and changes beyond that goes through operations that leave the secrets out
        assert_eq!(call(&st, "GET", "/api/battery", &laptop, Value::Null).await.0, 403);
        assert_eq!(call(&st, "GET", "/api/battery", &agent, Value::Null).await.0, 200);
        for (method, path) in [
            ("GET", "/api/state"),
            ("GET", "/api/photos"),
            ("GET", "/api/programme"),
            ("GET", "/api/log"),
            ("GET", "/api/settings"),
            ("PUT", "/api/settings"),
            ("POST", "/api/info/untis-test"),
            ("POST", "/api/info/calendar-test"),
            ("POST", "/api/update"),
            ("POST", "/api/package"),
            ("POST", "/api/frame-app/certificate"),
            ("POST", "/api/pairing-code"),
            ("POST", "/api/panels/x/approve"),
            ("DELETE", "/api/photos/1"),
        ] {
            assert_eq!(call(&st, method, path, &agent, json!({})).await.0, 403, "{method} {path}");
        }
        assert_eq!(call(&st, "POST", "/api/op/panels_list", &laptop, Value::Null).await.0, 403);
        assert_eq!(call(&st, "POST", "/api/op/panels_list", &agent, Value::Null).await.0, 200);
        assert_eq!(call(&st, "GET", "/api/auth/access", &agent, Value::Null).await.0, 403);
        assert_eq!(call(&st, "POST", "/api/auth/code", &agent, Value::Null).await.0, 403);
        assert_eq!(call(&st, "POST", "/api/op/tokens_create", &agent, json!({ "name": "more", "scope": "all" })).await.0, 403);
        assert_eq!(call(&st, "POST", "/api/op/tokens_list", &agent, Value::Null).await.0, 403);

        // trash and back
        assert_eq!(call(&st, "DELETE", "/api/tiles/work.open", &laptop, Value::Null).await.0, 200);
        assert_eq!(call(&st, "GET", "/api/tiles/work.open", &laptop, Value::Null).await.0, 404);
        assert_eq!(call(&st, "POST", "/api/op/tiles_restore", &laptop, json!({ "key": "work.open" })).await.0, 200);
        let (_, v) = call(&st, "GET", "/api/op", &laptop, Value::Null).await;
        let names: Vec<&str> = v["operations"].as_array().unwrap().iter().filter_map(|o| o["name"].as_str()).collect();
        assert!(names.contains(&"tiles_set") && !names.contains(&"panels_configure") && !names.contains(&"tokens_create"));

        // revoked means out, at once
        tokens::revoke(&st.db, tokens::list(&st.db).iter().find(|t| t.name == "laptop").unwrap().id);
        assert_eq!(call(&st, "GET", "/api/tiles", &laptop, Value::Null).await.0, 401);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Saving from the web app: masked calendar links stay; a stale mask or a paste into one
    /// refuses the save instead of losing a calendar.
    #[tokio::test]
    async fn calendar_masks_on_save() {
        let (st, dir) = state();
        let cal = |name: &str, url: &str| crate::settings::Calendar { name: name.into(), url: url.into(), ..Default::default() };
        let mut s = st.db.settings();
        s.info.calendars = vec![cal("Mum", "https://calendar.google.com/calendar/ical/a/private-1/basic.ics"), cal("Dad", "https://calendar.google.com/calendar/ical/b/private-2/basic.ics")];
        st.db.save_settings(&s).unwrap();
        // what a page got: masks with keys
        let page = |st: &Shared| crate::settings::Settings { info: st.db.settings().info.masked(), ..st.db.settings() };
        let tab_a = page(&st);
        // saved back unchanged, with something else changed: the links stay
        let mut sent = tab_a.clone();
        sent.schedule.paused = true;
        assert!(crate::api::save_settings(&st, sent).is_ok());
        assert_eq!(st.db.settings().info.calendars, s.info.calendars);
        // tab B gives Mum a new link; tab A, still open, saves something else: refused, Mum stays
        let mut tab_b = page(&st);
        tab_b.info.calendars[0].url = "https://calendar.google.com/calendar/ical/a/private-9/basic.ics".into();
        assert!(crate::api::save_settings(&st, tab_b).is_ok());
        let mut late = tab_a.clone();
        late.schedule.paused = false;
        assert!(crate::api::save_settings(&st, late).is_err());
        let now = st.db.settings();
        assert_eq!(now.info.calendars.len(), 2);
        assert!(now.info.calendars[0].url.ends_with("private-9/basic.ics") && now.schedule.paused);
        // a paste that landed inside a mask changes nothing
        let mut garbage = page(&st);
        let mask = garbage.info.calendars[1].url.clone();
        garbage.info.calendars[1].url = format!("{mask}https://calendar.google.com/x.ics");
        assert!(crate::api::save_settings(&st, garbage).is_err());
        assert_eq!(st.db.settings().info.calendars, now.info.calendars);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// An agent's settings_set saves the stored calendars as they are: a link stored twice and
    /// one from before the link checks stay, and the operation is not refused for them.
    #[tokio::test]
    async fn settings_set_keeps_calendars_as_stored() {
        let (st, dir) = state();
        let cal = |name: &str, url: &str| crate::settings::Calendar { name: name.into(), url: url.into(), multiday: false, ..Default::default() };
        let mut s = st.db.settings();
        s.info.calendars = vec![cal("Bins", "https://waste.example.org/feed.ics"), cal("Bins too", "https://waste.example.org/feed.ics"), cal("Old", "calendar.example.org/feed.ics")];
        st.db.save_settings(&s).unwrap();
        let agent = tokens::create(&st.db, "agent", Scope::All, "").unwrap().1;
        let (code, v) = call(&st, "POST", "/api/op/settings_set", &agent, json!({ "settings": { "schedule": { "paused": true } } })).await;
        assert_eq!(code, 200, "{v}");
        let now = st.db.settings();
        assert!(now.schedule.paused);
        assert_eq!(now.info.calendars, s.info.calendars);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Settings through an operation: everything but the secrets, which neither come out nor change.
    #[tokio::test]
    async fn settings_without_their_secrets() {
        let (st, dir) = state();
        let mut s = st.db.settings();
        s.info.calendars = vec![crate::settings::Calendar { name: "Family".into(), url: "https://calendar.example/private-abc123/basic.ics".into(), ..Default::default() }];
        s.info.untis.kids = vec![crate::settings::UntisKid { name: "Kid".into(), server: "school.example".into(), school: "gym".into(), user: "kid.login".into(), password: "hunter2".into(), ..Default::default() }];
        s.sources.insert("github".into(), json!({ "token": "github_pat_sesame", "repos": ["octocat/hello-world"] }));
        st.db.save_settings(&s).unwrap();
        let (agent, laptop) = (tokens::create(&st.db, "agent", Scope::All, "").unwrap().1, tokens::create(&st.db, "laptop", Scope::Tiles, "").unwrap().1);

        assert_eq!(call(&st, "POST", "/api/op/settings_get", &laptop, json!({})).await.0, 403);
        let (code, v) = call(&st, "POST", "/api/op/settings_get", &agent, json!({})).await;
        assert_eq!(code, 200);
        let text = v.to_string();
        for secret in ["private-abc123", "calendar.example", "hunter2", "kid.login", "school.example", "sesame", "••••"] {
            assert!(!text.contains(secret), "{secret} in {text}");
        }
        assert_eq!(v["settings"]["info"]["calendars"][0]["name"], "Family");
        assert_eq!(v["settings"]["schedule"]["paused"], false);

        // one value changes; calendars and logins stay as they are
        let (code, v) = call(&st, "POST", "/api/op/settings_set", &agent, json!({ "settings": { "schedule": { "paused": true }, "info": { "school_holidays": true } } })).await;
        assert_eq!(code, 200, "{v}");
        let now = st.db.settings();
        assert!(now.schedule.paused && now.info.school_holidays);
        assert_eq!(now.info.calendars, s.info.calendars);
        assert_eq!(now.info.untis, s.info.untis);
        assert_eq!(now.schedule.weekday, s.schedule.weekday);

        // the secrets cannot be reached, a typo is named, a foreign address is not fetched
        let set = |body: Value| call(&st, "POST", "/api/op/settings_set", &agent, json!({ "settings": body }));
        assert_eq!(set(json!({ "info": { "calendars": [] } })).await.0, 403);
        assert_eq!(set(json!({ "info": { "untis": { "kids": [] } } })).await.0, 403);
        assert_eq!(set(json!({ "sources": { "github": { "token": "other" } } })).await.0, 403);
        assert_eq!(set(json!({ "sources": { "github": null } })).await.0, 403);
        let (code, v) = set(json!({ "schedule": { "pause": true } })).await;
        assert!(code == 400 && v["error"].as_str().unwrap().contains("schedule.pause"), "{v}");
        assert_eq!(set(json!({ "info": { "ski": [{ "name": "x", "url": "http://192.168.1.1/admin" }] } })).await.0, 400);
        assert_eq!(set(json!({ "info": { "ski": [{ "name": "x", "url": "https://www.bergfex.evil.example/x" }] } })).await.0, 400);
        assert_eq!(set(json!({ "language": "xx" })).await.0, 400);
        assert!(st.db.settings().info.ski.is_empty());
        assert_eq!(set(json!({ "schedule": { "timezone": "Nowhere/None" } })).await.0, 400);
        assert_eq!(st.db.settings().info.untis.kids[0].password, "hunter2");
        assert_eq!(st.db.settings().sources["github"]["token"], "github_pat_sesame");
        // what is not secret may change; the token stays
        let (code, v) = set(json!({ "sources": { "github": { "repos": ["octocat/spoon-knife"] } } })).await;
        assert_eq!(code, 200, "{v}");
        assert_eq!(v["settings"]["sources"]["github"], json!({ "repos": ["octocat/spoon-knife"] }));
        assert_eq!(st.db.settings().sources["github"], json!({ "token": "github_pat_sesame", "repos": ["octocat/spoon-knife"] }));
        // no way around: the sources as a whole, a source as a string, too many repositories
        let before = st.db.settings();
        assert_eq!(set(json!({ "sources": null })).await.0, 400);
        assert_eq!(set(json!({ "sources": { "github": "x" } })).await.0, 403);
        let many: Vec<String> = (0..101).map(|i| format!("octocat/r{i}")).collect();
        assert_eq!(set(json!({ "sources": { "github": { "repos": many } } })).await.0, 400);
        assert_eq!(st.db.settings(), before);

        // the log names hosts, never the path of an address
        st.db.event("warn", "Calendar: HTTP 404 from https://calendar.example/private-abc123/basic.ics", None);
        let (_, v) = call(&st, "POST", "/api/op/log_get", &agent, json!({})).await;
        assert!(v["events"][0]["text"].as_str().unwrap().ends_with("https://calendar.example/…"), "{v}");

        // pictures and programme answer, also with nothing in them
        assert_eq!(call(&st, "POST", "/api/op/pictures_list", &agent, json!({})).await.1["pictures"], json!([]));
        assert_eq!(call(&st, "POST", "/api/op/pictures_delete", &agent, json!({ "id": 5 })).await.0, 404);
        assert_eq!(call(&st, "POST", "/api/op/programme_get", &agent, json!({ "days": 2 })).await.0, 200);
        assert_eq!(call(&st, "POST", "/api/op/frame_now", &agent, json!({})).await.0, 200);
        assert_eq!(call(&st, "POST", "/api/op/frame_now", &laptop, json!({})).await.0, 403);
        let _ = std::fs::remove_dir_all(dir);
    }

    async fn tool(st: &Shared, token: &str, name: &str, args: Value) -> Value {
        let (code, v) = call(st, "POST", "/mcp", token, json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": { "name": name, "arguments": args } })).await;
        assert_eq!(code, 200, "{v}");
        v["result"].clone()
    }

    #[tokio::test]
    async fn an_agent_puts_a_board_on_the_panel() {
        let (st, dir) = state();
        let (_, agent) = tokens::create(&st.db, "agent", Scope::All, "").unwrap();
        let hello = json!({ "device_id": "e1002_ddeeff", "kind": "seeed_e1002", "fw_version": "1" });
        call(&st, "POST", "/api/v1/device/discover", "", hello.clone()).await;
        st.db.conn().execute("UPDATE devices SET approved=1", []).unwrap();
        let (_, v) = call(&st, "POST", "/api/v1/device/discover", "", hello).await;
        let panel = v["device_token"].as_str().unwrap().to_string();

        // MCP: the handshake, the tools, a notification
        let (code, h, _) = send(&st, "POST", "/mcp", &[], json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize" }).to_string()).await;
        assert_eq!(code, 401);
        assert!(h["www-authenticate"].to_str().unwrap().contains("resource_metadata=\"http://192.168.1.10:8765/.well-known/oauth-protected-resource/mcp\""));
        let (_, v) = call(&st, "POST", "/mcp", &agent, json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-06-18" } })).await;
        assert_eq!((v["result"]["protocolVersion"].as_str(), v["result"]["capabilities"]["tools"].is_object()), (Some("2025-06-18"), true));
        assert_eq!(call(&st, "POST", "/mcp", &agent, json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })).await.0, 202);
        let (_, v) = call(&st, "POST", "/mcp", &agent, json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" })).await;
        let tools = v["result"]["tools"].as_array().unwrap();
        assert!(tools.iter().any(|t| t["name"] == "panels_configure" && t["inputSchema"]["type"] == "object"));
        assert!(!tools.iter().any(|t| t["name"].as_str().unwrap().starts_with("tokens_")));
        let (_, v) = call(&st, "POST", "/mcp", &agent, json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": { "name": "nope" } })).await;
        assert_eq!(v["error"]["code"], -32602);
        assert_eq!(send(&st, "GET", "/mcp", &[("authorization", &format!("Bearer {agent}"))], String::new()).await.0, 405);
        let other_site = [("authorization", format!("Bearer {agent}")), ("origin", "https://evil.example".to_string())];
        let other_site: Vec<(&str, &str)> = other_site.iter().map(|(k, v)| (*k, v.as_str())).collect();
        assert_eq!(send(&st, "POST", "/mcp", &other_site, "{}".into()).await.0, 403);

        // a tile, a page for it, a schedule that shows it all day
        assert_eq!(tool(&st, &agent, "tiles_set", json!({ "key": "work.build", "kind": "status", "state": "ok", "label": "Build" })).await["isError"], false);
        let r = tool(&st, &agent, "panels_configure", json!({ "id": "e1002_ddeeff", "mode": "own", "pages": { "desk": { "kind": "board", "title": "Desk", "tiles": ["work.build", "work.later"] } }, "schedule": [{ "from": "00:00", "until": "23:55", "every_minutes": 5, "page": "desk" }] })).await;
        assert_eq!(r["isError"], false, "{r}");
        let r = tool(&st, &agent, "panels_configure", json!({ "id": "e1002_ddeeff", "schedule": [{ "from": "07:00", "page": "nowhere" }] })).await;
        assert_eq!(r["isError"], true);
        // a call that fails changes nothing, not even how the panel hangs
        let r = tool(&st, &agent, "panels_configure", json!({ "id": "e1002_ddeeff", "mount": "portrait_cw", "schedule": [{ "from": "07:00", "page": "nowhere" }] })).await;
        assert_eq!(r["isError"], true);
        assert_eq!(st.db.device("e1002_ddeeff").unwrap().mount, None);
        let r = tool(&st, &agent, "panels_configure", json!({ "id": "e1002_ddeeff", "mount": "sideways" })).await;
        assert_eq!(r["isError"], true);
        let r = tool(&st, &agent, "panels_configure", json!({ "id": "e1002_ddeeff", "mount": "portrait_cw" })).await;
        assert_eq!(r["isError"], false, "{r}");
        assert_eq!(st.db.device("e1002_ddeeff").unwrap().mount.as_deref(), Some("portrait_cw"));
        assert_eq!(tool(&st, &agent, "panels_configure", json!({ "id": "e1002_ddeeff", "mount": "landscape" })).await["isError"], false);
        let r = tool(&st, &agent, "panels_preview", json!({ "id": "e1002_ddeeff", "page": "desk" })).await;
        assert_eq!((r["content"][0]["type"].as_str(), r["content"][0]["mimeType"].as_str()), (Some("image"), Some("image/png")));
        let r = tool(&st, &agent, "tiles_preview", json!({ "kind": "number", "value": 3, "label": "Draft" })).await;
        assert_eq!(r["content"][0]["type"], "image");
        assert!(tiles::get(&st.db, "draft").is_none(), "a preview stores nothing");

        // the panel gets the board; the same tiles make no new picture, a new value does
        let auth = format!("Bearer {panel}");
        let (code, h, body) = send(&st, "GET", "/api/v1/device/e1002_ddeeff/frame", &[("authorization", &auth)], String::new()).await;
        assert_eq!((code, body.len()), (200, 800 * 480 / 2));
        let sleep: i64 = h["x-sleep-seconds"].to_str().unwrap().parse().unwrap();
        assert!((60..=400).contains(&sleep), "{sleep}");
        let etag = h["etag"].to_str().unwrap().to_string();
        let again = [("authorization", auth.as_str()), ("if-none-match", etag.as_str())];
        assert_eq!(send(&st, "GET", "/api/v1/device/e1002_ddeeff/frame", &again, String::new()).await.0, 304);
        tool(&st, &agent, "tiles_set", json!({ "key": "work.build", "state": "problem", "text": "main is red" })).await;
        let (code, h, _) = send(&st, "GET", "/api/v1/device/e1002_ddeeff/frame", &again, String::new()).await;
        assert_eq!(code, 200);
        assert_ne!(h["etag"].to_str().unwrap(), etag);

        // back to mirroring: the pages stay for later
        let r = tool(&st, &agent, "panels_configure", json!({ "id": "e1002_ddeeff", "mode": "mirror" })).await;
        assert!(r["content"][0]["text"].as_str().unwrap().contains("\"desk\""));
        assert_eq!(send(&st, "GET", "/api/v1/device/e1002_ddeeff/frame", &[("authorization", &auth)], String::new()).await.0, 204);
        // like the frame, but tiles instead of its photo: a board at the frame's times
        let r = tool(&st, &agent, "panels_configure", json!({ "id": "e1002_ddeeff", "mirror": { "kind": "board", "tiles": ["work.build"] } })).await;
        assert_eq!(r["isError"], false, "{r}");
        let (code, _, body) = send(&st, "GET", "/api/v1/device/e1002_ddeeff/frame", &[("authorization", &auth)], String::new()).await;
        assert_eq!((code, body.len()), (200, 800 * 480 / 2));
        assert_eq!(tool(&st, &agent, "panels_configure", json!({ "id": "e1002_ddeeff", "mirror": { "kind": "collage" } })).await["isError"], true);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The iPhone Shortcut's key: it adds pictures, named after the phone, and reaches nothing else.
    #[tokio::test]
    async fn an_upload_key_only_adds_pictures() {
        let (st, dir) = state();
        let (_, key) = tokens::create(&st.db, "Kim's iPhone", Scope::Upload, "").unwrap();
        let mut jpg = vec![];
        image::RgbImage::from_fn(640, 360, |x, y| image::Rgb([(x / 3) as u8, (y / 2) as u8, 90])).write_to(&mut std::io::Cursor::new(&mut jpg), image::ImageFormat::Jpeg).unwrap();
        let boundary = "rahmen-test-boundary";
        let form_of = |by: Option<&str>, pics: &[&[u8]]| {
            let mut b: Vec<u8> = vec![];
            if let Some(by) = by {
                b.extend(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"by\"\r\n\r\n{by}\r\n").as_bytes());
            }
            for (i, pic) in pics.iter().enumerate() {
                b.extend(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"IMG_{i}.jpg\"\r\nContent-Type: image/jpeg\r\n\r\n").as_bytes());
                b.extend(*pic);
                b.extend(b"\r\n");
            }
            b.extend(format!("--{boundary}--\r\n").as_bytes());
            b
        };
        let form = |by: Option<&str>| form_of(by, &[&jpg]);
        let post = |body: Vec<u8>| {
            let st = st.clone();
            let bearer = format!("Bearer {key}");
            async move {
                let mut req = Request::builder()
                    .method("POST")
                    .uri("/api/photos")
                    .header("host", "192.168.1.10:8765")
                    .header("content-type", format!("multipart/form-data; boundary={boundary}"))
                    .header("authorization", bearer)
                    .body(Body::from(body))
                    .unwrap();
                req.extensions_mut().insert(ConnectInfo("192.168.1.50:40000".parse::<SocketAddr>().unwrap()));
                let resp = app(st).oneshot(req).await.unwrap();
                let code = resp.status().as_u16();
                (code, serde_json::from_slice::<Value>(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap_or(Value::Null))
            }
        };
        // the key names the giver, whoever the form claims to be; it learns counts, not ids
        let (code, v) = post(form(Some("Mum"))).await;
        assert_eq!((code, v["added"].as_u64()), (200, Some(1)), "{v}");
        let id: i64 = st.db.conn().query_row("SELECT max(id) FROM photos", [], |r| r.get(0)).unwrap();
        assert_eq!(st.db.photo(id).unwrap().added_by.as_deref(), Some("Kim's iPhone"));
        // the same picture again is no new one; one in the trash stays there
        st.db.conn().execute("UPDATE photos SET deleted_at=? WHERE id=?", rusqlite::params![now(), id]).unwrap();
        let (code, v) = post(form(None)).await;
        assert_eq!((code, v["added"].as_u64(), v["existing"].as_u64()), (200, Some(0), Some(1)));
        assert!(st.db.photo(id).unwrap().deleted_at.is_some(), "an upload key brings nothing back from the trash");
        // one picture per request
        let mut other = vec![];
        image::RgbImage::from_fn(300, 200, |x, _| image::Rgb([x as u8, 40, 200])).write_to(&mut std::io::Cursor::new(&mut other), image::ImageFormat::Jpeg).unwrap();
        let mut third = vec![];
        image::RgbImage::from_fn(300, 200, |_, y| image::Rgb([30, y as u8, 10])).write_to(&mut std::io::Cursor::new(&mut third), image::ImageFormat::Jpeg).unwrap();
        let (code, v) = post(form_of(None, &[&other, &third])).await;
        assert_eq!((code, v["added"].as_u64(), v["errors"].as_array().map(Vec::len)), (200, Some(1), Some(1)), "{v}");
        // a picture that claims to be huge is refused before it is decoded
        let mut huge = vec![];
        image::GrayImage::new(crate::render::MAX_SIDE + 1, 2).write_to(&mut std::io::Cursor::new(&mut huge), image::ImageFormat::Png).unwrap();
        let (code, v) = post(form_of(None, &[&huge])).await;
        assert_eq!((code, v["added"].as_u64()), (200, Some(0)));
        assert!(v["errors"][0].as_str().unwrap().contains("too large"), "{v}");
        // a body beyond the limit is cut off
        let big = vec![0u8; tokens::UPLOAD_BODY + 1];
        assert_ne!(post(form_of(None, &[&big])).await.0, 200);

        let picture = format!("/photos/{id}/image");
        for (method, path) in [
            ("GET", "/api/photos"),
            ("GET", picture.as_str()),
            ("GET", "/api/battery"),
            ("GET", "/api/tiles"),
            ("PUT", "/api/tiles/x.y"),
            ("POST", "/api/op/photos_list"),
            ("POST", "/api/op/tiles_list"),
            ("POST", "/mcp"),
            ("DELETE", "/api/photos/1"),
            ("GET", "/api/settings"),
        ] {
            assert_eq!(call(&st, method, path, &key, json!({})).await.0, 403, "{method} {path}");
        }
        // and should a route ever let it through, no operation runs for it
        let actor = Actor::Token(tokens::check(&st.db, &key).unwrap());
        assert!(ALL.iter().all(|op| !op.allowed(&actor)), "an operation admits an upload key");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// OAuth never hands out an upload key, even when asked for one.
    #[tokio::test]
    async fn oauth_never_issues_an_upload_key() {
        let (st, dir) = state();
        let session = "test-session";
        let hash: String = Sha256::digest(session.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
        st.db.conn().execute("INSERT INTO sessions(token_hash, via, created_at, last_seen) VALUES(?,'password',?,?)", rusqlite::params![hash, now(), now()]).unwrap();
        let cookie = format!("{}={session}", crate::auth::COOKIE);
        let (_, v) = call(&st, "POST", "/oauth/register", "", json!({ "client_name": "Phone app", "redirect_uris": ["http://localhost/callback"] })).await;
        let client = v["client_id"].as_str().unwrap().to_string();
        let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(b"a-verifier-that-is-long-enough-to-be-a-pkce-verifier-0123456789"));
        let ask = format!("/oauth/authorize?response_type=code&client_id={client}&redirect_uri=http%3A%2F%2Flocalhost%3A5555%2Fcallback&state=xyz&code_challenge={challenge}&code_challenge_method=S256&scope=upload&resource=http%3A%2F%2F192.168.1.10%3A8765%2Fmcp");
        let (code, _, body) = send(&st, "GET", &ask, &[("cookie", &cookie)], String::new()).await;
        let html = String::from_utf8(body).unwrap();
        assert_eq!(code, 200);
        assert!(!html.contains("value=\"upload\""), "the page offers no upload key");
        let id = html.split("name=\"id\" value=\"").nth(1).unwrap().split('"').next().unwrap().to_string();
        let form = [("content-type", "application/x-www-form-urlencoded"), ("origin", "http://192.168.1.10:8765"), ("cookie", cookie.as_str())];
        assert_eq!(send(&st, "POST", "/oauth/authorize", &form, format!("id={id}&decision=allow&scope=upload")).await.0, 400);
        assert!(tokens::list(&st.db).is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn an_application_signs_in_with_oauth() {
        let (st, dir) = state();
        // somebody signed in at home
        let session = "test-session";
        let hash: String = Sha256::digest(session.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
        st.db.conn().execute("INSERT INTO sessions(token_hash, via, created_at, last_seen) VALUES(?,'password',?,?)", rusqlite::params![hash, now(), now()]).unwrap();
        let cookie = format!("{}={session}", crate::auth::COOKIE);

        let (code, v) = call(&st, "GET", "/.well-known/oauth-protected-resource/mcp", "", Value::Null).await;
        assert_eq!((code, v["resource"].as_str(), v["authorization_servers"][0].as_str()), (200, Some("http://192.168.1.10:8765/mcp"), Some("http://192.168.1.10:8765")));
        let (_, v) = call(&st, "GET", "/.well-known/oauth-authorization-server", "", Value::Null).await;
        assert_eq!((v["issuer"].as_str(), v["code_challenge_methods_supported"][0].as_str()), (Some("http://192.168.1.10:8765"), Some("S256")));

        assert_eq!(call(&st, "POST", "/oauth/register", "", json!({ "client_name": "Evil", "redirect_uris": ["http://evil.example/cb"] })).await.0, 400);
        let (code, v) = call(&st, "POST", "/oauth/register", "", json!({ "client_name": "Assistant", "redirect_uris": ["http://localhost/callback"] })).await;
        assert_eq!(code, 201);
        let client = v["client_id"].as_str().unwrap().to_string();

        let verifier = "a-verifier-that-is-long-enough-to-be-a-pkce-verifier-0123456789";
        let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        let ask = |redirect: &str| format!("/oauth/authorize?response_type=code&client_id={client}&redirect_uri={redirect}&state=xyz&code_challenge={challenge}&code_challenge_method=S256&scope=values%20tiles%20all&resource=http%3A%2F%2F192.168.1.10%3A8765%2Fmcp");
        let page = |b: Vec<u8>| String::from_utf8(b).unwrap();

        // not signed in: off to the sign-in page, nothing is offered
        let (_, _, body) = send(&st, "GET", &ask("http%3A%2F%2Flocalhost%3A5555%2Fcallback"), &[], String::new()).await;
        assert!(page(body).contains("#/anmelden"));
        // an address the application did not register is refused, not redirected to
        let (code, h, _) = send(&st, "GET", &ask("https%3A%2F%2Fevil.example%2Fcb"), &[("cookie", &cookie)], String::new()).await;
        assert!(code == 400 && !h.contains_key("location"));

        let (code, _, body) = send(&st, "GET", &ask("http%3A%2F%2Flocalhost%3A5555%2Fcallback"), &[("cookie", &cookie)], String::new()).await;
        let html = page(body);
        assert!(code == 200 && html.contains("Assistant") && html.contains("localhost:5555"));
        let id = html.split("name=\"id\" value=\"").nth(1).unwrap().split('"').next().unwrap().to_string();
        assert!(!html.contains("checked"), "nothing is preselected");
        let form = [("content-type", "application/x-www-form-urlencoded"), ("origin", "http://192.168.1.10:8765"), ("cookie", cookie.as_str())];
        // the answer needs the session, this server's own page as sender, and a choice
        assert_eq!(send(&st, "POST", "/oauth/authorize", &form[..2], format!("id={id}&decision=allow&scope=all")).await.0, 400);
        let foreign = [form[0], ("origin", "https://evil.example"), form[2]];
        assert_eq!(send(&st, "POST", "/oauth/authorize", &foreign, format!("id={id}&decision=allow&scope=all")).await.0, 400);
        assert_eq!(send(&st, "POST", "/oauth/authorize", &[form[0], form[2]], format!("id={id}&decision=allow&scope=all")).await.0, 400);
        let (code, h, _) = send(&st, "POST", "/oauth/authorize", &form, format!("id={id}&decision=allow&scope=tiles&prefix=work.")).await;
        let to = h["location"].to_str().unwrap().to_string();
        assert!(code == 303 && to.starts_with("http://localhost:5555/callback?iss=http%3A%2F%2F192.168.1.10%3A8765&code=") && to.ends_with("&state=xyz"), "{code} {to}");
        let grant = to.split("code=").nth(1).unwrap().split('&').next().unwrap().to_string();
        // the page's answer works once
        assert_eq!(send(&st, "POST", "/oauth/authorize", &form, format!("id={id}&decision=allow&scope=all")).await.0, 400);

        let form = [("content-type", "application/x-www-form-urlencoded")];
        let trade = |verifier: &str| format!("grant_type=authorization_code&code={grant}&client_id={client}&redirect_uri=http%3A%2F%2Flocalhost%3A5555%2Fcallback&code_verifier={verifier}");
        // a wrong verifier burns the code
        let (st2, dir2) = (st.clone(), dir.clone());
        let (code, _, body) = send(&st2, "POST", "/oauth/token", &form, trade(verifier)).await;
        let v: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!((code, v["token_type"].as_str(), v["scope"].as_str(), v["expires_in"].as_i64()), (200, Some("Bearer"), Some("tiles"), Some(3600)));
        assert_eq!(send(&st, "POST", "/oauth/token", &form, trade(verifier)).await.0, 400, "a code works once");
        let (access, refresh) = (v["access_token"].as_str().unwrap().to_string(), v["refresh_token"].as_str().unwrap().to_string());

        // what the person allowed: tiles under work., nothing else
        let r = tool(&st, &access, "tiles_set", json!({ "key": "work.a", "kind": "text", "text": "hello" })).await;
        assert_eq!(r["isError"], false, "{r}");
        assert_eq!(tool(&st, &access, "tiles_set", json!({ "key": "home.a", "kind": "text", "text": "hello" })).await["isError"], true);
        assert_eq!(tool(&st, &access, "panels_list", json!({})).await["isError"], true);

        // renewed: the old pair is dead
        let (code, _, body) = send(&st, "POST", "/oauth/token", &form, format!("grant_type=refresh_token&refresh_token={refresh}&client_id={client}")).await;
        let v: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(code, 200);
        assert_eq!(call(&st, "GET", "/api/tiles", &access, Value::Null).await.0, 401);
        assert_eq!(call(&st, "GET", "/api/tiles", v["access_token"].as_str().unwrap(), Value::Null).await.0, 200);
        // … and it is a token like the others: listed for the person, revocable
        let listed = tokens::list(&st.db);
        assert_eq!((listed.len(), listed[0].name.as_str(), listed[0].client_id.is_some()), (1, "Assistant", true));
        let _ = std::fs::remove_dir_all(dir2);
    }

    /// Without grants every token reaches exactly what it reached before #54: the panel
    /// operations admit `all` and nothing else, every other operation is unchanged. (The
    /// path allowlist, `auth::token_may`, is not touched by grants.)
    #[test]
    fn tokens_without_grants_reach_what_they_did() {
        // what each operation needed before #54, pinned by name
        const BEFORE: [(&str, &str); 27] = [
            ("tiles_kinds", "any"), ("tiles_list", "any"), ("tiles_get", "any"), ("tiles_set", "any"), ("tiles_delete", "tiles"),
            ("tiles_restore", "tiles"), ("tiles_preview", "any"), ("panels_list", "all"), ("panels_get", "all"), ("panels_configure", "all"),
            ("panels_preview", "all"), ("frame_now", "all"), ("programme_get", "all"), ("programme_set", "all"), ("pictures_list", "all"),
            ("pictures_update", "all"), ("pictures_delete", "all"), ("pictures_restore", "all"), ("pictures_show_next", "all"), ("log_get", "all"),
            ("settings_get", "all"), ("settings_set", "all"), ("tokens_list", "person"), ("tokens_create", "person"), ("tokens_revoke", "person"),
            ("picture_add", "person"), ("picture_renew", "person"),
        ];
        // new since then, for people only
        const NEW: [&str; 3] = ["tokens_grant", "tokens_ungrant", "recipes_delete"];
        // and for people and tokens with everything
        const NEW_ALL: [&str; 8] = ["recipes_add", "recipes_plan", "recipes_import", "recipes_list", "recipes_set", "recipes_show", "recipes_hide", "recipes_preview"];
        assert_eq!(ALL.len(), BEFORE.len() + NEW.len() + NEW_ALL.len(), "a new operation: add it to this table");
        let (st, dir) = state();
        for scope in [Scope::Upload, Scope::Values, Scope::Tiles, Scope::All] {
            let (t, _) = tokens::create(&st.db, scope.name(), scope, "").unwrap();
            let a = Actor::Token(tokens::get(&st.db, t.id).unwrap());
            for op in ALL {
                let need = BEFORE.iter().find(|(n, _)| *n == op.name).map(|(_, n)| *n).unwrap_or_else(|| {
                    if NEW_ALL.contains(&op.name) {
                        return "all";
                    }
                    assert!(NEW.contains(&op.name), "{} is not in the table", op.name);
                    "person"
                });
                let before = match need {
                    "any" => scope != Scope::Upload,
                    "tiles" => scope >= Scope::Tiles,
                    "all" => scope == Scope::All,
                    _ => false,
                };
                assert_eq!(op.allowed(&a), before, "{} with {}", op.name, scope.name());
            }
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A `panel.pages` grant (#54): one panel, boards of its own tiles, no photos, no
    /// `rahmen.*`; taken away, it stops at the next call.
    #[tokio::test]
    async fn a_grant_arranges_one_panel_and_no_more() {
        let (st, dir) = state();
        for id in ["e1002_aaaaaa", "e1002_bbbbbb"] {
            let hello = json!({ "device_id": id, "kind": "seeed_e1002", "fw_version": "1" });
            call(&st, "POST", "/api/v1/device/discover", "", hello).await;
        }
        st.db.conn().execute("UPDATE devices SET approved=1", []).unwrap();
        let (desk, secret) = tokens::create(&st.db, "remora", Scope::Tiles, "remora.").unwrap();
        let (_, other) = tokens::create(&st.db, "other", Scope::Tiles, "").unwrap();
        call(&st, "PUT", "/api/tiles/remora.prs", &secret, json!({ "kind": "list", "label": "PRs", "lines": ["#1"] })).await;
        call(&st, "PUT", "/api/tiles/x.secret", &other, json!({ "kind": "text", "text": "not yours" })).await;
        let board = |tiles: Value| json!({ "id": "e1002_aaaaaa", "mirror": { "kind": "board", "tiles": tiles } });

        // without the grant: nothing
        assert_eq!(call(&st, "POST", "/api/op/panels_configure", &secret, board(json!(["remora.prs"]))).await.0, 403);
        // a grant for a panel that does not exist, or for an upload key, is refused
        assert!(tokens::grant(&st.db, desk.id, "panel.everything", "e1002_aaaaaa").is_err());
        let (up, _) = tokens::create(&st.db, "phone", Scope::Upload, "").unwrap();
        assert!(tokens::grant(&st.db, up.id, tokens::PANEL_PAGES, "e1002_aaaaaa").is_err());
        let r = tokens_grant(&st, &Actor::Person, &json!({ "id": desk.id, "grant": "panel.pages", "target": "e1002_nope" }).as_object().unwrap().clone());
        assert!(r.is_err());
        let t = tokens::grant(&st.db, desk.id, tokens::PANEL_PAGES, "e1002_aaaaaa").unwrap();

        // with it: its own tiles on its one panel
        let (code, v) = call(&st, "POST", "/api/op/panels_configure", &secret, board(json!(["remora.prs"]))).await;
        assert_eq!(code, 200, "{v}");
        // a key nobody filled yet is not taken: it could be one the household fills later
        assert_eq!(call(&st, "POST", "/api/op/panels_configure", &secret, board(json!(["remora.later"]))).await.0, 403);
        assert_eq!(call(&st, "POST", "/api/op/panels_preview", &secret, json!({ "id": "e1002_aaaaaa" })).await.0, 200);
        let (_, v) = call(&st, "POST", "/api/op/panels_list", &secret, json!({})).await;
        assert_eq!(v["panels"].as_array().unwrap().len(), 1);
        // not another panel, not even to learn whether it exists
        let other_panel = json!({ "id": "e1002_bbbbbb", "mirror": { "kind": "board", "tiles": ["remora.prs"] } });
        assert_eq!(call(&st, "POST", "/api/op/panels_configure", &secret, other_panel).await.0, 403);
        assert_eq!(call(&st, "POST", "/api/op/panels_get", &secret, json!({ "id": "e1002_nope" })).await.0, 403);
        // not the household's appointments, not another token's tile, not a photo
        for bad in [json!(["rahmen.today"]), json!(["x.secret"]), json!(["elsewhere.new"])] {
            assert_eq!(call(&st, "POST", "/api/op/panels_configure", &secret, board(bad.clone())).await.0, 403, "{bad}");
            let draft = json!({ "id": "e1002_aaaaaa", "draft": { "kind": "board", "tiles": bad } });
            assert_eq!(call(&st, "POST", "/api/op/panels_preview", &secret, draft).await.0, 403);
        }
        let photo = json!({ "id": "e1002_aaaaaa", "mirror": { "kind": "photo", "tiles": [] } });
        assert_eq!(call(&st, "POST", "/api/op/panels_configure", &secret, photo).await.0, 403);
        let photo = json!({ "id": "e1002_aaaaaa", "draft": { "kind": "photo", "tiles": [] } });
        assert_eq!(call(&st, "POST", "/api/op/panels_preview", &secret, photo).await.0, 403);
        // own pages that keep a photo page of the household's are refused as a whole
        let own = json!({ "id": "e1002_aaaaaa", "mode": "own", "pages": { "desk": { "kind": "board", "tiles": ["remora.prs"] }, "evening": { "kind": "photo" } }, "schedule": [{ "from": "08:00", "page": "desk" }] });
        assert_eq!(call(&st, "POST", "/api/op/panels_configure", &secret, own).await.0, 403);
        // what is not shown now is checked as well: it would go live with the household's next switch
        let hidden = json!({ "id": "e1002_aaaaaa", "mirror": { "kind": "board", "tiles": ["remora.prs"] }, "pages": { "fam": { "kind": "photo", "tiles": ["rahmen.today", "rahmen.tomorrow"] } }, "schedule": [{ "from": "08:00", "page": "fam" }] });
        assert_eq!(call(&st, "POST", "/api/op/panels_configure", &secret, hidden).await.0, 403);
        let hidden = json!({ "id": "e1002_aaaaaa", "mode": "own", "pages": { "desk": { "kind": "board", "tiles": ["remora.prs"] } }, "schedule": [{ "from": "08:00", "page": "desk" }], "mirror": { "kind": "photo", "tiles": ["rahmen.today"] } });
        assert_eq!(call(&st, "POST", "/api/op/panels_configure", &secret, hidden).await.0, 403);
        assert_eq!(pages::config(&st.db, "e1002_aaaaaa").mirror.tiles, vec!["remora.prs".to_string()], "nothing of it was stored");
        // nor by naming, with a schedule alone, a photo page the household keeps unused
        let mut cfg = pages::config(&st.db, "e1002_aaaaaa");
        cfg.pages.insert("fam".into(), Page { kind: "photo".into(), tiles: vec!["rahmen.today".into()], ..Default::default() });
        pages::save_config(&st.db, "e1002_aaaaaa", &mut cfg).unwrap();
        let sched = json!({ "id": "e1002_aaaaaa", "schedule": [{ "from": "08:00", "page": "fam" }] });
        assert_eq!(call(&st, "POST", "/api/op/panels_configure", &secret, sched).await.0, 403);
        assert!(pages::config(&st.db, "e1002_aaaaaa").schedule.is_empty());
        // its own pages, with the household's default photo mirror left alone, are fine
        let own = json!({ "id": "e1002_aaaaaa", "mode": "own", "pages": { "desk": { "kind": "board", "tiles": ["remora.prs"] } }, "schedule": [{ "from": "08:00", "page": "desk" }] });
        assert_eq!(call(&st, "POST", "/api/op/panels_configure", &secret, own).await.0, 200);
        let back = json!({ "id": "e1002_aaaaaa", "mode": "mirror", "mirror": { "kind": "board", "tiles": ["remora.prs"] } });
        assert_eq!(call(&st, "POST", "/api/op/panels_configure", &secret, back).await.0, 200);
        // the household put its appointments on the panel: the token can no longer preview it
        let mut cfg = pages::config(&st.db, "e1002_aaaaaa");
        cfg.mirror.tiles.push("rahmen.today".into());
        pages::save_config(&st.db, "e1002_aaaaaa", &mut cfg).unwrap();
        assert_eq!(call(&st, "POST", "/api/op/panels_preview", &secret, json!({ "id": "e1002_aaaaaa" })).await.0, 403);
        // and nothing else opens with the grant
        for op in ["settings_get", "pictures_list", "programme_get", "tokens_list"] {
            assert_eq!(call(&st, "POST", &format!("/api/op/{op}"), &secret, json!({})).await.0, 403, "{op}");
        }

        // taken away: the very next call is refused, the token still fills its tiles
        assert!(tokens::ungrant(&st.db, desk.id, t.grants[0].id));
        assert_eq!(call(&st, "POST", "/api/op/panels_get", &secret, json!({ "id": "e1002_aaaaaa" })).await.0, 403);
        assert_eq!(call(&st, "PUT", "/api/tiles/remora.prs", &secret, json!({ "lines": ["#2"] })).await.0, 200);
        // a panel the household forgot takes its grants along: one announcing the same id later
        // is not the panel that was allowed, and an unconnected panel gets no grant
        tokens::grant(&st.db, desk.id, tokens::PANEL_PAGES, "e1002_aaaaaa").unwrap();
        use axum::extract::{Path, State};
        crate::api::panel_action(State(st.clone()), Path(("e1002_aaaaaa".to_string(), "forget".to_string())), None).await.map_err(|_| "forget").unwrap();
        assert!(tokens::get(&st.db, desk.id).unwrap().grants.is_empty());
        call(&st, "POST", "/api/v1/device/discover", "", json!({ "device_id": "e1002_aaaaaa", "kind": "seeed_e1002", "fw_version": "1" })).await;
        assert_eq!(call(&st, "POST", "/api/op/panels_get", &secret, json!({ "id": "e1002_aaaaaa" })).await.0, 403);
        let r = tokens_grant(&st, &Actor::Person, &json!({ "id": desk.id, "grant": "panel.pages", "target": "e1002_aaaaaa" }).as_object().unwrap().clone());
        assert!(r.is_err(), "not connected yet");
        // even a grant left in the table opens nothing while the panel is not connected
        tokens::grant(&st.db, desk.id, tokens::PANEL_PAGES, "e1002_aaaaaa").unwrap();
        assert_eq!(call(&st, "POST", "/api/op/panels_get", &secret, json!({ "id": "e1002_aaaaaa" })).await.0, 403);
        let (_, v) = call(&st, "POST", "/api/op/panels_list", &secret, json!({})).await;
        assert!(v["panels"].as_array().unwrap().is_empty());
        // revoking a token drops its grants
        tokens::revoke(&st.db, desk.id);
        let left: i64 = st.db.conn().query_row("SELECT COUNT(*) FROM token_grants", [], |r| r.get(0)).unwrap();
        assert_eq!(left, 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn a_token_adds_its_pages_next_to_the_households() {
        let (st, dir) = state();
        let hello = json!({ "device_id": "e1002_aaaaaa", "kind": "seeed_e1002", "fw_version": "1" });
        call(&st, "POST", "/api/v1/device/discover", "", hello).await;
        st.db.conn().execute("UPDATE devices SET approved=1", []).unwrap();
        let (desk, secret) = tokens::create(&st.db, "remora", Scope::Tiles, "remora.").unwrap();
        let (other, other_secret) = tokens::create(&st.db, "other", Scope::Tiles, "x.").unwrap();
        call(&st, "PUT", "/api/tiles/remora.prs", &secret, json!({ "kind": "list", "label": "PRs", "lines": ["#1"] })).await;
        call(&st, "PUT", "/api/tiles/x.build", &other_secret, json!({ "kind": "text", "text": "green" })).await;
        let grant = tokens::grant(&st.db, desk.id, tokens::PANEL_PAGES, "e1002_aaaaaa").unwrap();
        tokens::grant(&st.db, other.id, tokens::PANEL_PAGES, "e1002_aaaaaa").unwrap();
        let cfgure = |v: Value| async { call(&st, "POST", "/api/op/panels_configure", &secret, v).await };
        let ours = |c: &PanelConfig| (c.pages.iter().filter(|(_, p)| p.owner.is_none()).map(|(n, p)| (n.clone(), p.clone())).collect::<Vec<_>>(), c.schedule.iter().filter(|e| e.page != "remora").cloned().collect::<Vec<_>>());

        // the household's own pages, dormant while it mirrors the frame
        let household = json!({ "id": "e1002_aaaaaa", "mode": "mirror",
            "pages": { "fam": { "kind": "photo", "tiles": ["rahmen.today"] }, "kids": { "kind": "board", "tiles": ["rahmen.tomorrow"] } },
            "schedule": [{ "from": "19:00", "page": "fam" }, { "from": "07:00", "page": "fam" }, { "days": ["mon"], "from": "12:00", "page": "kids" }] });
        assert!(panels_configure(&st, &Actor::Person, household.as_object().unwrap()).is_ok());
        let before = ours(&pages::config(&st.db, "e1002_aaaaaa"));

        // a token can't switch to own pages while that makes the household's times live
        let switch = json!({ "id": "e1002_aaaaaa", "mode": "own", "pages": { "remora": { "kind": "board", "tiles": ["remora.prs"] } },
            "schedule": [{ "from": "08:00", "page": "remora" }] });
        let (code, v) = cfgure(switch).await;
        assert_eq!(code, 403);
        assert!(v.to_string().contains("household switches it in the web app"), "{v}");
        assert_eq!(pages::config(&st.db, "e1002_aaaaaa").mode, "mirror");
        // it adds its page and its times, which wait; the household's stay, in their order
        let add = json!({ "id": "e1002_aaaaaa", "pages": { "remora": { "kind": "board", "tiles": ["remora.prs"], "owner": "someone" } },
            "schedule": [{ "from": "08:00", "until": "18:00", "every_minutes": 30, "page": "remora" }] });
        let (code, v) = cfgure(add).await;
        assert_eq!(code, 200, "{v}");
        assert_eq!(pages::config(&st.db, "e1002_aaaaaa").mode, "mirror");
        // the household switches
        let mut own = serde_json::to_value(pages::config(&st.db, "e1002_aaaaaa")).unwrap();
        own["id"] = json!("e1002_aaaaaa");
        own["mode"] = json!("own");
        assert!(panels_configure(&st, &Actor::Person, own.as_object().unwrap()).is_ok());
        let cfg = pages::config(&st.db, "e1002_aaaaaa");
        assert_eq!(ours(&cfg), before);
        assert_eq!(cfg.pages["remora"].owner.as_deref(), Some("remora"), "stamped with the token, whatever it sent");
        assert_eq!(cfg.schedule.len(), 4);
        assert_eq!(cfg.mode, "own");
        // at its own times its page shows, also where the household has a time (Monday 12:00)
        let tz = chrono_tz::UTC;
        let monday_noon = chrono::TimeZone::with_ymd_and_hms(&tz, 2026, 12, 28, 12, 0, 0).unwrap().timestamp();
        assert_eq!(cfg.plan(tz, monday_noon).0.map(|(_, p)| p), Some("remora"));
        assert_eq!(cfg.plan(tz, monday_noon - 3600 * 5).0.map(|(_, p)| p), Some("fam"));

        // the household's pages can't be taken over by name, nor scheduled
        let clash = json!({ "id": "e1002_aaaaaa", "pages": { "fam": { "kind": "board", "tiles": ["remora.prs"] } } });
        assert_eq!(cfgure(clash).await.0, 403);
        for page in ["fam", "kids", "nothing"] {
            let sched = json!({ "id": "e1002_aaaaaa", "schedule": [{ "from": "06:00", "page": page }] });
            assert_eq!(cfgure(sched).await.0, 403, "{page}");
        }
        // nor touched, renamed or reordered through a schedule: a copy of the household's times,
        // moved, renamed or in another order, is refused as a whole
        let reorder = json!({ "id": "e1002_aaaaaa", "schedule": [{ "from": "07:00", "page": "fam" }, { "from": "19:00", "page": "fam" }, { "from": "08:00", "page": "remora" }] });
        assert_eq!(cfgure(reorder).await.0, 403);
        let rename = json!({ "id": "e1002_aaaaaa", "pages": { "remora": { "kind": "board", "tiles": ["remora.prs"] } }, "schedule": [{ "from": "07:00", "page": "family" }] });
        assert_eq!(cfgure(rename).await.0, 403);
        assert_eq!(ours(&pages::config(&st.db, "e1002_aaaaaa")), before);

        // its next call replaces only its own times
        let again = json!({ "id": "e1002_aaaaaa", "schedule": [{ "from": "09:00", "page": "remora" }] });
        assert_eq!(cfgure(again).await.0, 200);
        let cfg = pages::config(&st.db, "e1002_aaaaaa");
        assert_eq!(ours(&cfg), before);
        assert_eq!(cfg.schedule.last().map(|e| e.from.as_str()), Some("09:00"));
        assert_eq!(cfg.schedule.len(), 4);

        // another token can't change or schedule this token's page, and adds its own beside it
        let theirs = json!({ "id": "e1002_aaaaaa", "pages": { "remora": { "kind": "board", "tiles": ["x.build"] } } });
        assert_eq!(call(&st, "POST", "/api/op/panels_configure", &other_secret, theirs).await.0, 403);
        let theirs = json!({ "id": "e1002_aaaaaa", "schedule": [{ "from": "10:00", "page": "remora" }] });
        assert_eq!(call(&st, "POST", "/api/op/panels_configure", &other_secret, theirs).await.0, 403);
        let theirs = json!({ "id": "e1002_aaaaaa", "pages": { "build": { "kind": "board", "tiles": ["x.build"] } }, "schedule": [{ "from": "10:00", "page": "build" }] });
        assert_eq!(call(&st, "POST", "/api/op/panels_configure", &other_secret, theirs).await.0, 200);
        let cfg = pages::config(&st.db, "e1002_aaaaaa");
        assert_eq!(cfg.pages["build"].owner.as_deref(), Some("other"));
        assert_eq!(cfg.pages["remora"].tiles, vec!["remora.prs".to_string()]);

        // the household saves the page as the web app sends it, owners included: they stay
        let mut sent = serde_json::to_value(&cfg).unwrap();
        sent["id"] = json!("e1002_aaaaaa");
        assert!(panels_configure(&st, &Actor::Person, sent.as_object().unwrap()).is_ok());
        let cfg = pages::config(&st.db, "e1002_aaaaaa");
        assert_eq!((cfg.pages["remora"].owner.as_deref(), cfg.pages["build"].owner.as_deref()), (Some("remora"), Some("other")));
        assert!(cfg.schedule.iter().all(|e| (e.page == "remora") == (e.owner.as_deref() == Some("remora"))));

        // taking its page away takes its times along, the others' stay
        let none = json!({ "id": "e1002_aaaaaa", "pages": {} });
        assert_eq!(cfgure(none).await.0, 200);
        let cfg = pages::config(&st.db, "e1002_aaaaaa");
        assert!(!cfg.pages.contains_key("remora") && cfg.pages.contains_key("build"));
        assert!(cfg.schedule.iter().all(|e| e.page != "remora"));
        assert_eq!(ours(&cfg).0, before.0);

        // a grant taken away leaves the pages where they are
        let add = json!({ "id": "e1002_aaaaaa", "pages": { "remora": { "kind": "board", "tiles": ["remora.prs"] } }, "schedule": [{ "from": "08:00", "page": "remora" }] });
        assert_eq!(cfgure(add).await.0, 200);
        assert!(tokens::ungrant(&st.db, desk.id, grant.grants[0].id));
        assert!(pages::config(&st.db, "e1002_aaaaaa").pages.contains_key("remora"));

        // an older config, or one from a newer server with fields this one doesn't know, reads
        let p: Page = serde_json::from_str(r#"{"kind":"board","tiles":["a"],"later":1}"#).unwrap();
        assert_eq!(p.owner, None);
        let e: pages::Entry = serde_json::from_str(r#"{"from":"08:00","page":"a","later":true}"#).unwrap();
        assert_eq!(e.page, "a");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn a_token_leaves_what_is_the_households() {
        let (st, dir) = state();
        let hello = json!({ "device_id": "e1002_aaaaaa", "kind": "seeed_e1002", "fw_version": "1" });
        call(&st, "POST", "/api/v1/device/discover", "", hello).await;
        st.db.conn().execute("UPDATE devices SET approved=1", []).unwrap();
        let (desk, secret) = tokens::create(&st.db, "remora", Scope::Tiles, "remora.").unwrap();
        call(&st, "PUT", "/api/tiles/remora.prs", &secret, json!({ "kind": "list", "label": "PRs", "lines": ["#1"] })).await;
        tokens::grant(&st.db, desk.id, tokens::PANEL_PAGES, "e1002_aaaaaa").unwrap();
        let cfgure = |v: Value| async { call(&st, "POST", "/api/op/panels_configure", &secret, v).await };
        let person = |v: Value| panels_configure(&st, &Actor::Person, v.as_object().unwrap()).map(|_| ()).map_err(|e| e.msg);
        let board = json!({ "kind": "board", "tiles": ["remora.prs"] });

        // a fresh panel shows the frame's photo: the token's pages wait there, and with nothing of
        // the household's scheduled it may switch to them itself
        let early = json!({ "id": "e1002_aaaaaa", "pages": { "early": board }, "schedule": [{ "from": "05:00", "page": "early" }] });
        assert_eq!(cfgure(early).await.0, 200);
        assert_eq!(pages::config(&st.db, "e1002_aaaaaa").mode, "mirror");
        assert_eq!(cfgure(json!({ "id": "e1002_aaaaaa", "mode": "own" })).await.0, 200);
        assert_eq!(cfgure(json!({ "id": "e1002_aaaaaa", "mode": "mirror" })).await.0, 403, "back to the frame's photo");

        // own pages, and a mirror with the household's photo and appointments, dormant
        person(json!({ "id": "e1002_aaaaaa", "mode": "own", "mirror": { "kind": "photo", "tiles": ["rahmen.today"] },
            "pages": { "fam": { "kind": "photo", "tiles": ["rahmen.today"] } }, "schedule": [{ "from": "07:00", "page": "fam" }] })).unwrap();
        // switching back to that mirror would show them: refused, nothing stored
        assert_eq!(cfgure(json!({ "id": "e1002_aaaaaa", "mode": "mirror" })).await.0, 403);
        assert_eq!(pages::config(&st.db, "e1002_aaaaaa").mode, "own");
        // with a mirror of its own tiles it may; the mirror belongs to no one
        let mirror = json!({ "id": "e1002_aaaaaa", "mode": "mirror", "mirror": { "kind": "board", "tiles": ["remora.prs"], "owner": "someone-else" } });
        assert_eq!(cfgure(mirror).await.0, 200);
        assert_eq!(pages::config(&st.db, "e1002_aaaaaa").mirror.owner, None);
        // but not back again: that would show the household's fam at 07:00
        assert_eq!(cfgure(json!({ "id": "e1002_aaaaaa", "mode": "own" })).await.0, 403);
        let mut back = serde_json::to_value(pages::config(&st.db, "e1002_aaaaaa")).unwrap();
        back["id"] = json!("e1002_aaaaaa");
        back["mode"] = json!("own");
        person(back).unwrap();

        // the household puts the token's page into a time of its own
        let add = json!({ "id": "e1002_aaaaaa", "pages": { "news": board }, "schedule": [{ "from": "08:00", "page": "news", "owner": "someone-else" }] });
        assert_eq!(cfgure(add).await.0, 200);
        let mut cfg = serde_json::to_value(pages::config(&st.db, "e1002_aaaaaa")).unwrap();
        assert_eq!(cfg["schedule"][1]["owner"], json!("remora"), "stamped with the token");
        cfg["schedule"].as_array_mut().unwrap().insert(0, json!({ "from": "06:00", "page": "news" }));
        cfg["id"] = json!("e1002_aaaaaa");
        person(cfg).unwrap();
        // the token's next schedule keeps that time: it is the household's, though it shows the token's page
        assert_eq!(cfgure(json!({ "id": "e1002_aaaaaa", "schedule": [{ "from": "09:00", "page": "news" }] })).await.0, 200);
        let froms = |c: &PanelConfig| c.schedule.iter().map(|e| (e.from.clone(), e.owner.clone())).collect::<Vec<_>>();
        let r = Some("remora".to_string());
        assert_eq!(froms(&pages::config(&st.db, "e1002_aaaaaa")), vec![("06:00".into(), None), ("07:00".into(), None), ("09:00".into(), r.clone())]);
        // and the page that time shows can't be taken away under it
        assert_eq!(cfgure(json!({ "id": "e1002_aaaaaa", "pages": {} })).await.0, 403);
        assert!(pages::config(&st.db, "e1002_aaaaaa").pages.contains_key("news"));

        // the household replaces the token's page by one of its own with the same name: it is the
        // household's now, the token is not stuck, and can't take it away
        person(json!({ "id": "e1002_aaaaaa", "mode": "own", "pages": { "fam": { "kind": "photo", "tiles": ["rahmen.today"] }, "news": { "kind": "photo" } },
            "schedule": [{ "from": "07:00", "page": "fam" }, { "from": "12:00", "page": "news" }] })).unwrap();
        assert_eq!(pages::config(&st.db, "e1002_aaaaaa").pages["news"].owner, None);
        let desk_page = json!({ "id": "e1002_aaaaaa", "pages": { "desk": board }, "schedule": [{ "from": "08:00", "page": "desk" }] });
        assert_eq!(cfgure(desk_page).await.0, 200);
        assert_eq!(cfgure(json!({ "id": "e1002_aaaaaa", "pages": {} })).await.0, 200);
        let cfg = pages::config(&st.db, "e1002_aaaaaa");
        assert_eq!(cfg.pages.keys().collect::<Vec<_>>(), vec!["fam", "news"]);
        assert_eq!(froms(&cfg), vec![("07:00".into(), None), ("12:00".into(), None)]);
        let _ = std::fs::remove_dir_all(dir);
    }
}
