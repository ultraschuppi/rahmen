//! A recipe from a link: the household pastes (or shares) the address of a page on one of the
//! recipe sites below, and only the recipe is kept, nothing around it.
//!
//! The sites describe their recipes for search engines as schema.org data (JSON-LD); that is
//! read, not the page's layout, so advertising never gets in and a new design breaks nothing.
//! One page is fetched, once, when somebody asks for it: no search, no crawling, no pictures.

use anyhow::{bail, Result};
use serde_json::Value;

use crate::recipes::{self, Input, Recipe};
use crate::source_check::{self, Look, State};
use crate::sources::registry::Client;

/// Where recipes may come from, by name and host: Chefkoch and the next three in Germany by
/// visits (Similarweb, cooking and recipes, September 2026).
pub const SITES: [(&str, &str); 4] = [
    ("Chefkoch", "chefkoch.de"),
    ("Emmi kocht einfach", "emmikochteinfach.de"),
    ("Einfach Backen", "einfachbacken.de"),
    ("Einfach Kochen", "einfachkochen.de"),
];

/// The hosts the fetch may reach, also by a redirect.
const HOSTS: &[&str] = &[
    "chefkoch.de", "www.chefkoch.de", "mobile.chefkoch.de",
    "emmikochteinfach.de", "www.emmikochteinfach.de",
    "einfachbacken.de", "www.einfachbacken.de",
    "einfachkochen.de", "www.einfachkochen.de",
];

/// The links in what somebody pasted or an app shared ("Look at this: https://…"), to whatever
/// site. A page's title may name its site too ("Lasagne | chefkoch.de").
fn links(text: &str) -> impl Iterator<Item = &str> {
    let start = |w: &str| ["https://", "http://", "www."].iter().any(|p| w.starts_with(p)) || HOSTS.iter().any(|h| w.starts_with(h));
    text.split_whitespace().map(|w| w.trim_matches(['<', '>', '"', '(', ')', ',', '„', '“'])).filter(move |w| start(&w.to_lowercase()))
}

/// The link to show when none of them is a recipe's: a whole address before a mere host.
pub fn link(text: &str) -> Option<&str> {
    links(text).find(|w| w.contains("://")).or_else(|| links(text).next())
}

/// The address of a recipe in such a text, without what only tracks: query and fragment.
pub fn address(text: &str) -> Result<String, String> {
    let first = link(text).ok_or_else(|| tr!("There is no link in this.", "Darin steht kein Link."))?;
    links(text).find_map(|w| recipe_address(w).ok()).map_or_else(|| recipe_address(first), Ok)
}

fn recipe_address(word: &str) -> Result<String, String> {
    let rest = word.split_once("://").map_or(word, |(_, r)| r);
    let rest = rest.split(['?', '#']).next().unwrap_or_default();
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let host = host.to_ascii_lowercase();
    if !HOSTS.contains(&host.as_str()) {
        let sites = SITES.map(|(name, _)| name).join(", ");
        return Err(tr!("Recipes can be fetched from {sites}. Any other you can enter by hand.", "Rezepte lassen sich holen von {sites}. Jedes andere kannst du von Hand eintragen."));
    }
    if path.is_empty() {
        return Err(tr!("This link leads to the start page, not to a recipe.", "Dieser Link führt zur Startseite, nicht zu einem Rezept."));
    }
    Ok(format!("https://{host}/{path}"))
}

/// Fetches the recipe behind a link and keeps it. A link fetched before gives the recipe that
/// is already there, with whatever the household changed in it.
pub fn import(db: &crate::db::Db, text: &str) -> Result<Recipe, String> {
    let url = address(text)?;
    if let Some(r) = recipes::list(db).into_iter().find(|r| r.source == url) {
        return Ok(r);
    }
    let page = Client::fixed(HOSTS).read(&url).map_err(|e| {
        let why = e.to_string();
        tr!("The page could not be fetched: {why}", "Die Seite ließ sich nicht holen: {why}")
    })?;
    let mut input = parse(&page).map_err(|e| e.to_string())?;
    input.source = Some(url);
    recipes::save(db, None, input)
}

/// Two recipes per site, to see whether it can still be read (`source_check`).
const EXAMPLES: [(&str, [&str; 2]); 4] = [
    ("chefkoch.de", ["https://www.chefkoch.de/rezepte/745721177147257/Lasagne.html", "https://www.chefkoch.de/rezepte/1208161226570428/Der-perfekte-Pfannkuchen-gelingt-einfach-immer.html"]),
    ("emmikochteinfach.de", ["https://emmikochteinfach.de/chili-sin-carne-rezept-schnell-einfach/", "https://emmikochteinfach.de/gemuesecurry/"]),
    ("einfachbacken.de", ["https://www.einfachbacken.de/rezepte/emmerbrot-das-urbrot-grundrezept", "https://www.einfachbacken.de/rezepte/maulwurfkuchen-mit-banane"]),
    ("einfachkochen.de", ["https://www.einfachkochen.de/rezepte/jaegerpfanne-dein-neues-lieblingsrezept", "https://www.einfachkochen.de/rezepte/hirschgulasch-nach-omas-geheimrezept"]),
];

/// Whether a site of `SITES` still gives whole recipes. The second page is asked only when the
/// first fails.
pub fn look(host: &str) -> Look {
    let pages = EXAMPLES.iter().find(|(h, _)| *h == host).map(|(_, p)| p.as_slice()).unwrap_or_default();
    let mut looks = vec![];
    for url in pages {
        looks.push(look_at(url));
        if looks.last().is_some_and(|l| l.is_ok()) {
            break;
        }
    }
    source_check::any(looks)
}

fn look_at(url: &str) -> Look {
    let page = Client::fixed(HOSTS).read(url).map_err(|e| (State::Unreachable, format!("{url}: {e:#}")))?;
    let r = parse(&page).map_err(|e| (State::Changed, format!("{url}: {e:#}")))?;
    let count = |t: &Option<String>| t.as_deref().unwrap_or_default().lines().count();
    let (title, ingredients, steps) = (r.title.clone().unwrap_or_default(), count(&r.ingredients), count(&r.steps));
    if title.is_empty() || ingredients < 3 || steps < 2 || r.note.is_none_or(|n| n.is_empty()) {
        return Err((State::Changed, format!("{url}: incomplete, {ingredients} ingredients, {steps} steps")));
    }
    Ok(())
}

/// The recipe in a page.
pub fn parse(page: &str) -> Result<Input> {
    let Some(r) = blocks(page).iter().find_map(|v| recipe_in(v, 0)) else {
        bail!(tr!("There is no recipe on this page.", "Auf dieser Seite steht kein Rezept."));
    };
    of_schema(&r)
}

/// A recipe from a file: one of our export, or a schema.org recipe. Its source is kept only
/// when it is a recipe's address on one of the sites: it becomes a link in the web app.
pub fn from_json(v: &Value) -> Result<Input> {
    let text = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
    let source = |k: &str| text(k).and_then(|s| address(&s).ok());
    if let Some(r) = recipe_in(v, 0) {
        return Ok(Input { source: source("url"), ..of_schema(&r)? });
    }
    if text("title").is_none() {
        bail!(tr!("not a recipe", "kein Rezept"));
    }
    Ok(Input { title: text("title"), note: text("note"), ingredients: text("ingredients"), steps: text("steps"), source: source("source") })
}

fn of_schema(r: &serde_json::Map<String, Value>) -> Result<Input> {
    let text = |k: &str| r.get(k).map(texts).unwrap_or_default();
    let title: String = text("name").first().cloned().unwrap_or_default().chars().take(80).collect();
    let ingredients = match r.get("recipeIngredient").or_else(|| r.get("ingredients")) {
        Some(v) => texts(v).into_iter().map(fraction).collect(),
        None => vec![],
    };
    let mut steps = vec![];
    if let Some(v) = r.get("recipeInstructions") {
        instructions(v, &mut steps, 0);
    }
    for s in &mut steps {
        *s = spaced(s);
    }
    // "Ich wünsche dir einen guten Appetit!" is no step
    if steps.len() > 1 && steps.last().is_some_and(|s| s.contains("Appetit") && s.split_whitespace().count() <= 8) {
        steps.pop();
    }
    if steps.is_empty() && ingredients.is_empty() {
        bail!(tr!("There is no recipe on this page.", "Auf dieser Seite steht kein Rezept."));
    }
    let note = [servings(r), time(r)].into_iter().flatten().collect::<Vec<_>>().join(" · ");
    Ok(Input {
        title: Some(title),
        note: Some(note.chars().take(120).collect()),
        ingredients: Some(ingredients.join("\n")),
        steps: Some(steps.join("\n")),
        source: None,
    })
}

/// "0.25 TL" as a cook writes it: "¼ TL".
fn fraction(line: String) -> String {
    for (n, f) in [("0.25 ", "¼ "), ("0.5 ", "½ "), ("0.75 ", "¾ "), ("1.5 ", "1½ "), ("2.5 ", "2½ ")] {
        if let Some(rest) = line.strip_prefix(n) {
            return format!("{f}{rest}");
        }
    }
    line
}

/// Puts the space back that got lost before a shouted word: "ruhen lassen.TIPP: …".
fn spaced(s: &str) -> String {
    let c: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    for (i, ch) in c.iter().enumerate() {
        let shout = ch.is_uppercase() && c.get(i + 1).is_some_and(|n| n.is_uppercase());
        if shout && i > 1 && ['.', '!', ')'].contains(&c[i - 1]) && (c[i - 2].is_lowercase() || c[i - 2] == ')') {
            out.push(' ');
        }
        out.push(*ch);
    }
    out
}

/// The JSON-LD blocks of a page.
fn blocks(page: &str) -> Vec<Value> {
    let lower = page.to_ascii_lowercase();
    let mut out = vec![];
    let mut at = 0;
    while let Some(i) = lower[at..].find("<script").map(|i| at + i) {
        let Some(open) = lower[i..].find('>').map(|e| i + e + 1) else { break };
        let Some(close) = lower[open..].find("</script").map(|e| open + e) else { break };
        if lower[i..open].contains("application/ld+json") {
            // line breaks inside strings are not JSON, but some pages have them
            let json: String = page[open..close].chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
            out.extend(serde_json::from_str(json.trim()).ok());
        }
        at = close;
    }
    out
}

/// The first recipe in a block: itself, in a list, in "@graph" or as a page's main thing.
fn recipe_in(v: &Value, depth: u8) -> Option<serde_json::Map<String, Value>> {
    if depth > 6 {
        return None;
    }
    match v {
        Value::Array(a) => a.iter().find_map(|x| recipe_in(x, depth + 1)),
        Value::Object(m) if is(v, "Recipe") => Some(m.clone()),
        Value::Object(m) => ["@graph", "mainEntity", "mainEntityOfPage"].iter().filter_map(|k| m.get(*k)).find_map(|x| recipe_in(x, depth + 1)),
        _ => None,
    }
}

fn is(v: &Value, kind: &str) -> bool {
    let named = |t: &Value| t.as_str().is_some_and(|t| t.rsplit('/').next() == Some(kind));
    match v.get("@type") {
        Some(Value::Array(a)) => a.iter().any(named),
        Some(t) => named(t),
        None => false,
    }
}

/// A text or a list of texts as lines without markup.
fn texts(v: &Value) -> Vec<String> {
    match v {
        Value::String(s) => plain(s),
        Value::Number(n) => vec![n.to_string()],
        Value::Array(a) => a.iter().flat_map(texts).collect(),
        _ => vec![],
    }
}

/// The steps: one text, a list of texts or HowToSteps, or sections of them with a name.
fn instructions(v: &Value, out: &mut Vec<String>, depth: u8) {
    if depth > 6 {
        return;
    }
    match v {
        Value::String(_) => out.extend(texts(v)),
        Value::Array(a) => a.iter().for_each(|x| instructions(x, out, depth + 1)),
        Value::Object(m) => {
            if let Some(list) = m.get("itemListElement") {
                if let Some(name) = m.get("name").map(texts).and_then(|n| n.into_iter().next()) {
                    out.push(format!("{}:", name.trim_end_matches(':')));
                }
                instructions(list, out, depth + 1);
            } else {
                // a step's text may come in pieces (Einfach Kochen); its name is often only
                // the start of the text again, else it says what the step is about
                let of = |k: &str| m.get(k).map(texts).unwrap_or_default();
                let (name, text) = (of("name").join(" "), of("text"));
                let text = if m.get("text").is_some_and(Value::is_array) { vec![text.join(" ")] } else { text };
                let begins = text.first().is_some_and(|t| t.starts_with(name.trim_end_matches(['.', '…'])));
                let counted = name.chars().any(|c| c.is_ascii_digit()) && name.split_whitespace().count() <= 2; // "Schritt 1"
                match text.split_first() {
                    Some((first, rest)) if !name.is_empty() && !begins && !counted => {
                        out.push(format!("{}: {first}", name.trim_end_matches([':', '.'])));
                        out.extend(rest.iter().cloned());
                    }
                    Some(_) => out.extend(text),
                    None => out.extend(Some(name).filter(|n| !n.is_empty())),
                }
            }
        }
        _ => {}
    }
}

/// "4 Portionen" from 4, "4", "4 Portionen" or a list of these (the one that says most).
fn servings(r: &serde_json::Map<String, Value>) -> Option<String> {
    let y = r.get("recipeYield").map(texts)?.into_iter().max_by_key(|s| s.chars().count())?;
    match y.parse::<f64>() {
        Ok(n) if n <= 0.0 => None,
        Ok(1.0) => Some(trh!("1 serving", "1 Portion")),
        Ok(_) => Some(trh!("{y} servings", "{y} Portionen")),
        Err(_) => Some(y),
    }
}

/// The whole time, else preparing and cooking together.
fn time(r: &serde_json::Map<String, Value>) -> Option<String> {
    let of = |k: &str| r.get(k).and_then(Value::as_str).and_then(minutes).unwrap_or(0);
    let all = match of("totalTime") {
        0 => of("prepTime") + of("cookTime"),
        n => n,
    };
    let (h, m) = (all / 60, all % 60);
    match (h, m) {
        (0, 0) => None,
        (0, m) => Some(trh!("{m} min", "{m} Min.")),
        (h, 0) => Some(trh!("{h} h", "{h} Std.")),
        (h, m) => Some(trh!("{h} h {m} min", "{h} Std. {m} Min.")),
    }
}

/// Minutes of an ISO 8601 duration: "PT1H30M", "P0DT0H45M", "PT90M".
fn minutes(s: &str) -> Option<u32> {
    let (mut total, mut n, mut date) = (0u32, String::new(), true);
    for c in s.trim().strip_prefix('P')?.chars() {
        match c {
            'T' => date = false,
            '0'..='9' | '.' => n.push(c),
            _ => {
                let v = std::mem::take(&mut n).parse::<f64>().ok()?.min(10_000.0) as u32;
                total += match (c, date) {
                    ('D', true) => v * 1440,
                    ('H', false) => v * 60,
                    ('M', false) => v,
                    _ => 0,
                };
            }
        }
    }
    Some(total)
}

/// Lines of plain text: tags out (block ends and `<br>` break the line), entities read.
fn plain(s: &str) -> Vec<String> {
    // some sites escape twice: "&lt;p&gt;" is markup as well
    let s = entities(s);
    let mut out = String::with_capacity(s.len());
    let mut rest = s.as_str();
    while let Some(i) = rest.find('<') {
        out.push_str(&rest[..i]);
        let tag = &rest[i + 1..];
        // "< 5 Minuten" is no tag
        let end = tag.find('>').filter(|_| tag.starts_with(|c: char| c.is_ascii_alphabetic() || c == '/' || c == '!'));
        let Some(end) = end else {
            out.push('<');
            rest = tag;
            continue;
        };
        let name: String = tag.trim_start_matches('/').chars().take_while(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase();
        if ["br", "p", "li", "ol", "ul", "div", "h2", "h3", "h4"].contains(&name.as_str()) {
            out.push('\n');
        }
        rest = &tag[end + 1..];
    }
    out.push_str(rest);
    entities(&out).lines().map(|l| l.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|l| !l.is_empty()).collect()
}

fn entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let end = rest.char_indices().take(10).find(|(_, c)| *c == ';').map(|(e, _)| e);
        let read = end.and_then(|e| {
            let name = &rest[1..e];
            match name.strip_prefix("#x").or_else(|| name.strip_prefix("#X")) {
                Some(hex) => u32::from_str_radix(hex, 16).ok().and_then(char::from_u32),
                None => named(name),
            }
        });
        match (read, end) {
            (Some(c), Some(e)) => {
                out.push(c);
                rest = &rest[e + 1..];
            }
            _ => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn named(name: &str) -> Option<char> {
    if let Some(n) = name.strip_prefix('#') {
        return n.parse().ok().and_then(char::from_u32);
    }
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => ' ',
        "auml" => 'ä',
        "ouml" => 'ö',
        "uuml" => 'ü',
        "Auml" => 'Ä',
        "Ouml" => 'Ö',
        "Uuml" => 'Ü',
        "szlig" => 'ß',
        "eacute" => 'é',
        "egrave" => 'è',
        "deg" => '°',
        "frac12" => '½',
        "frac14" => '¼',
        "frac34" => '¾',
        "ndash" => '–',
        "mdash" => '—',
        "hellip" => '…',
        "bdquo" => '„',
        "ldquo" => '“',
        "rdquo" => '”',
        "rsquo" => '’',
        "times" => '×',
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(json: &str) -> String {
        format!("<html><head><title>x</title><script>var ad = '<b>';</script><script type=\"application/ld+json\">{json}</script></head><body>Werbung</body></html>")
    }

    #[test]
    fn links_as_people_paste_them() {
        let ok = "https://www.chefkoch.de/rezepte/123/Lasagne.html";
        for t in [ok, "https://www.chefkoch.de/rezepte/123/Lasagne.html?utm_source=app#zutaten", "Schau mal: http://www.chefkoch.de/rezepte/123/Lasagne.html", "www.chefkoch.de/rezepte/123/Lasagne.html"] {
            assert_eq!(address(t).as_deref(), Ok(ok), "{t}");
        }
        assert!(address("einfachbacken.de/rezepte/kuchen").is_ok());
        // another site is no recipe address, but still a link the recipes page can show
        let other = "Suppe https://www.example.org/suppe?x=1";
        assert!(address(other).is_err());
        assert_eq!(link(other), Some("https://www.example.org/suppe?x=1"));
        assert_eq!(link("nur Text"), None);
        // the site's name in the title is not the link
        assert_eq!(address("Lasagne | chefkoch.de https://www.chefkoch.de/rezepte/123/Lasagne.html").as_deref(), Ok(ok));
        assert_eq!(link("Suppe | www.example.org https://www.example.org/suppe"), Some("https://www.example.org/suppe"));
        for t in ["Lasagne", "https://www.chefkoch.de/", "https://example.com/rezepte/1", "https://chefkoch.de.example.com/r/1", "https://chefkoch.de@example.com/r", "https://192.168.1.1/r", "ftp://www.chefkoch.de/r"] {
            assert!(address(t).is_err(), "{t}");
        }
        for (_, host) in SITES {
            assert!(EXAMPLES.iter().any(|(h, _)| *h == host), "{host} has no pages to check");
            assert!(HOSTS.contains(&host) && HOSTS.contains(&format!("www.{host}").as_str()));
        }
    }

    /// One text with line breaks, a bare number of servings, times apart.
    #[test]
    fn instructions_as_one_text() {
        let r = parse(&page(
            r#"[{"@type":"BreadcrumbList"},{"@context":"http://schema.org","@type":"Recipe","name":"K&auml;sesp&auml;tzle","recipeYield":"4","prepTime":"P0DT0H30M","cookTime":"P0DT1H0M","recipeIngredient":["400 g Mehl ","&frac12; TL  Salz"],"recipeInstructions":"Teig r&#252;hren.\n\nDurch die Presse
 dr&#xFC;cken.","author":{"name":"jemand"}}]"#,
        ))
        .unwrap();
        assert_eq!(r.title.as_deref(), Some("Käsespätzle"));
        assert_eq!(r.ingredients.as_deref(), Some("400 g Mehl\n½ TL Salz"));
        assert_eq!(r.steps.as_deref(), Some("Teig rühren.\nDurch die Presse drücken."));
        assert!(r.note.unwrap().contains('4'));
    }

    /// Steps in sections inside "@graph", with markup.
    #[test]
    fn instructions_in_sections() {
        let r = parse(&page(
            r#"{"@graph":[{"@type":"WebPage"},{"@type":["Recipe","Thing"],"name":"Kuchen","recipeYield":["12","12 Stücke"],"totalTime":"PT1H15M","recipeIngredient":["3 Eier"],"recipeInstructions":[{"@type":"HowToSection","name":"Boden","itemListElement":[{"@type":"HowToStep","text":"<p>Mehl <b>sieben</b>.</p>"},{"@type":"HowToStep","text":"Backen &amp; abkühlen."}]},{"@type":"HowToStep","text":"Bei < 5 °C lagern."}]}]}"#,
        ))
        .unwrap();
        assert_eq!(r.steps.as_deref(), Some("Boden:\nMehl sieben.\nBacken & abkühlen.\nBei < 5 °C lagern."));
        assert!(r.note.unwrap().starts_with("12 Stücke · 1 "));
    }

    /// Named steps and a step's text in pieces.
    #[test]
    fn step_names_and_pieces() {
        let r = parse(&page(
            r#"{"@type":"Recipe","name":"x","recipeInstructions":[{"@type":"HowToStep","name":"Schritt 1","text":"Rühren."},{"@type":"HowToStep","name":"Teig ruhen","text":"Teig ruhen lassen."},{"@type":"HowToStep","name":"Backen","text":"Bei 180 °C."},{"@type":"HowToStep","text":["Abkühlen.","Servieren."]},{"@type":"HowToStep","name":"Genießen"}]}"#,
        ))
        .unwrap();
        assert_eq!(r.steps.as_deref(), Some("Rühren.\nTeig ruhen lassen.\nBacken: Bei 180 °C.\nAbkühlen. Servieren.\nGenießen"));
    }

    #[test]
    fn tidied_for_the_kitchen() {
        let r = parse(&page(r#"{"@type":"Recipe","name":"x","recipeIngredient":["0.25 TL Salz","10.5 g Hefe"],"recipeInstructions":["Ruhen lassen.TIPP: z.B. im Ofen.","Ich wünsche dir einen guten Appetit!"]}"#)).unwrap();
        assert_eq!(r.ingredients.as_deref(), Some("¼ TL Salz\n10.5 g Hefe"));
        assert_eq!(r.steps.as_deref(), Some("Ruhen lassen. TIPP: z.B. im Ofen."));
    }

    #[test]
    fn a_page_without_a_recipe_says_so() {
        assert!(parse("<html>nichts</html>").is_err());
        assert!(parse(&page(r#"{"@type":"NewsArticle","name":"Zehn Tipps"}"#)).is_err());
        assert!(parse(&page("{kaputt")).is_err());
    }

    #[test]
    fn durations() {
        for (s, m) in [("PT45M", Some(45)), ("PT1H30M", Some(90)), ("P0DT0H45M", Some(45)), ("P1DT2H", Some(1560)), ("45", None)] {
            assert_eq!(minutes(s), m, "{s}");
        }
    }

    /// Every site still gives whole recipes: run daily by `.github/workflows/recipe-sites.yml`.
    /// Chefkoch refuses GitHub's servers (403): there it counts as not checked; a household's
    /// server checks it with `source_check`.
    /// `cargo test --release recipe_sites_live -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn recipe_sites_live() {
        use crate::source_check::State;
        let mut broken = vec![];
        for (_, host) in SITES {
            match look(host) {
                Ok(()) => println!("ok {host}"),
                Err((State::Unreachable, _)) if host == "chefkoch.de" && std::env::var_os("GITHUB_ACTIONS").is_some() => println!("::warning::{host} refuses GitHub's servers: not checked"),
                Err((state, why)) => {
                    why.lines().for_each(|l| println!("FAILED {state:?} {l}"));
                    broken.push(host);
                }
            }
        }
        assert!(broken.is_empty(), "no recipes any more from {}", broken.join(", "));
    }

    /// Real pages, by address or saved: `RAHMEN_RECIPE=https://… cargo test --release recipe_live -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn recipe_live() {
        for url in std::env::var("RAHMEN_RECIPE").expect("RAHMEN_RECIPE").split_whitespace() {
            // a saved page works as well
            let page = std::fs::read_to_string(url).or_else(|_| Client::fixed(HOSTS).read(&address(url).unwrap()));
            let r = page.and_then(|p| parse(&p));
            match r {
                Ok(r) => println!("== {url}\n{}\n{}\n--\n{}\n--\n{}\n", r.title.unwrap(), r.note.unwrap(), r.ingredients.unwrap(), r.steps.unwrap()),
                Err(e) => println!("== {url}: {e:#}\n"),
            }
        }
    }
}
