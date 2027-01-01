//! Two languages: English (the default) and German. Texts stand in the code as pairs, English
//! first: `tr!("Picture {id} ready", "Bild {id} vorbereitet")` (format arguments as in
//! `format!`, both texts must use the same ones). No dictionary files to keep in step.
//!
//! Which language:
//! - `tr!`: during a web request the browser's (header `x-lang` from the web app, else
//!   `Accept-Language`); outside a request the household's.
//! - `trh!`: always the household's (`settings.language`): the picture on the frame and the
//!   log, which everyone in the household reads.
//!
//! The household language is preset from the first browser that uses the web app and can be
//! changed in the settings.

use std::future::Future;
#[cfg(not(test))]
use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lang {
    En,
    De,
}

impl Lang {
    pub fn parse(s: &str) -> Option<Lang> {
        let s = s.trim().to_ascii_lowercase();
        if s.starts_with("de") {
            Some(Lang::De)
        } else if s.starts_with("en") {
            Some(Lang::En)
        } else {
            None
        }
    }

    /// The first language of an `Accept-Language` header that we have; English otherwise.
    pub fn from_accept(h: &str) -> Lang {
        h.split(',').filter_map(|part| Lang::parse(part.split(';').next().unwrap_or(""))).next().unwrap_or(Lang::En)
    }

    pub fn code(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::De => "de",
        }
    }
}

/// 0 = not chosen yet (English until then), 1 = English, 2 = German.
#[cfg(not(test))]
static HOUSEHOLD: AtomicU8 = AtomicU8::new(0);

tokio::task_local! {
    static REQUEST: Lang;
}

/// Sets the household language from `settings.language` ("" = not chosen yet).
pub fn set_household(code: &str) {
    let v = match Lang::parse(code) {
        Some(Lang::En) => 1,
        Some(Lang::De) => 2,
        None => 0,
    };
    #[cfg(not(test))]
    HOUSEHOLD.store(v, Ordering::Relaxed);
    #[cfg(test)]
    TEST_HOUSEHOLD.with(|h| h.set(v));
}

/// The stored household language: in tests per thread, so tests running side by side do not
/// switch each other's pictures to the other language mid-comparison (#90).
fn household_code() -> u8 {
    #[cfg(not(test))]
    return HOUSEHOLD.load(Ordering::Relaxed);
    #[cfg(test)]
    return TEST_HOUSEHOLD.with(|h| h.get());
}

#[cfg(test)]
thread_local! {
    static TEST_HOUSEHOLD: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
}

pub fn household() -> Lang {
    if household_code() == 2 { Lang::De } else { Lang::En }
}

pub fn household_chosen() -> bool {
    household_code() != 0
}

/// The language for a text now: the request's, else the household's.
pub fn lang() -> Lang {
    REQUEST.try_with(|l| *l).unwrap_or_else(|_| household())
}

/// The same for work that leaves the async threads (`spawn_blocking`).
pub fn scope_sync<T>(l: Lang, f: impl FnOnce() -> T) -> T {
    REQUEST.sync_scope(l, f)
}

/// Runs `f` with `l` as the request's language.
pub async fn scope<F: Future>(l: Lang, f: F) -> F::Output {
    REQUEST.scope(l, f).await
}

/// The language a request asks for: the web app's own choice, else the browser's.
pub fn of_headers(h: &axum::http::HeaderMap) -> Lang {
    if let Some(l) = h.get("x-lang").and_then(|v| v.to_str().ok()).and_then(Lang::parse) {
        return l;
    }
    h.get(axum::http::header::ACCEPT_LANGUAGE).and_then(|v| v.to_str().ok()).map(Lang::from_accept).unwrap_or(Lang::En)
}

/// English or German text, in the language of the request (or the household outside one).
#[macro_export]
macro_rules! tr {
    ($en:literal, $de:literal $(,)?) => {
        match $crate::i18n::lang() {
            $crate::i18n::Lang::De => format!($de),
            $crate::i18n::Lang::En => format!($en),
        }
    };
}

/// English or German text in the household language: for the picture and the log.
#[macro_export]
macro_rules! trh {
    ($en:literal, $de:literal $(,)?) => {
        match $crate::i18n::household() {
            $crate::i18n::Lang::De => format!($de),
            $crate::i18n::Lang::En => format!($en),
        }
    };
}

/// English or German text in a given language.
#[macro_export]
macro_rules! tr_in {
    ($lang:expr, $en:literal, $de:literal $(,)?) => {
        match $lang {
            $crate::i18n::Lang::De => format!($de),
            $crate::i18n::Lang::En => format!($en),
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accept_language() {
        assert_eq!(Lang::from_accept("de-DE,de;q=0.9,en;q=0.8"), Lang::De);
        assert_eq!(Lang::from_accept("fr-FR,fr;q=0.9,de;q=0.8"), Lang::De);
        assert_eq!(Lang::from_accept("en-US,en;q=0.9"), Lang::En);
        assert_eq!(Lang::from_accept("fr"), Lang::En);
    }

    #[tokio::test]
    async fn request_language_wins() {
        let n = 3;
        let de = scope(Lang::De, async { tr!("{n} pictures", "{n} Bilder") }).await;
        assert_eq!(de, "3 Bilder");
        let en = scope(Lang::En, async { tr!("{n} pictures", "{n} Bilder") }).await;
        assert_eq!(en, "3 pictures");
    }
}
