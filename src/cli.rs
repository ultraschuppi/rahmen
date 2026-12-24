//! `rahmen api …`: the operations (`ops.rs`) from a shell, on any computer.
//!
//! The same program that runs the server is the client: `rahmen api tiles_set key=work.open
//! value=12` sends the operation to the server named in `RAHMEN_URL` with the token in
//! `RAHMEN_TOKEN`. Nothing is known here about the operations themselves; `rahmen api` alone
//! asks the server which ones this token may use.

use anyhow::{bail, Context, Result};
use serde_json::{Map, Value};
use std::io::Read;
use std::path::PathBuf;

#[derive(clap::Args)]
pub struct ApiArgs {
    /// Address of the rahmen server
    #[arg(long, env = "RAHMEN_URL", default_value = "http://localhost:8765")]
    url: String,
    /// Access token (web app: Settings › Access, or `rahmen token create` on the server)
    #[arg(long, env = "RAHMEN_TOKEN", hide_env_values = true)]
    token: Option<String>,
    /// Where to write a picture an operation answers with (default: <operation>.png)
    #[arg(long)]
    out: Option<PathBuf>,
    /// The operation, e.g. tiles_set. Without one: lists the operations
    op: Option<String>,
    /// Arguments as key=value (values are read as JSON where they are JSON: value=12,
    /// lines='["a","b"]'), or one JSON object, or - to read a JSON object from standard input
    args: Vec<String>,
}

/// `key=value …` or one JSON object as the operation's arguments.
fn arguments(args: &[String], stdin: impl FnOnce() -> Result<String>) -> Result<Value> {
    let object = |text: &str| -> Result<Value> {
        let v: Value = serde_json::from_str(text).context("the arguments are not JSON")?;
        if !v.is_object() {
            bail!("the arguments must be a JSON object");
        }
        Ok(v)
    };
    match args {
        [one] if one == "-" => object(&stdin()?),
        [one] if one.trim_start().starts_with('{') => object(one),
        _ => {
            let mut m = Map::new();
            for a in args {
                let (k, v) = a.split_once('=').with_context(|| format!("'{a}': arguments are written key=value"))?;
                // 12, true, [..] and {..} mean what they say; everything else is a text
                let value = serde_json::from_str(v).ok().filter(|j: &Value| !j.is_string() && !j.is_null()).unwrap_or_else(|| Value::String(v.to_string()));
                m.insert(k.to_string(), value);
            }
            Ok(Value::Object(m))
        }
    }
}

pub fn run(a: &ApiArgs) -> Result<()> {
    let token = a.token.as_deref().filter(|t| !t.is_empty()).context("no token: set RAHMEN_TOKEN or pass --token")?;
    let base = a.url.trim_end_matches('/');
    let agent: ureq::Agent = ureq::config::Config::builder()
        .timeout_global(Some(std::time::Duration::from_secs(60)))
        .http_status_as_error(false)
        .user_agent(concat!("rahmen-cli/", env!("CARGO_PKG_VERSION")))
        .build()
        .new_agent();
    let auth = format!("Bearer {token}");
    let Some(op) = &a.op else {
        let mut resp = agent.get(&format!("{base}/api/op")).header("authorization", &auth).call().with_context(|| format!("cannot reach {base}"))?;
        let v: Value = resp.body_mut().read_json().context("unexpected answer")?;
        if let Some(e) = v["error"].as_str() {
            bail!("{e}");
        }
        for o in v["operations"].as_array().into_iter().flatten() {
            let args: Vec<&str> = o["arguments"]["properties"].as_object().map(|p| p.keys().map(String::as_str).collect()).unwrap_or_default();
            println!("{}  {}\n    {}\n", o["name"].as_str().unwrap_or_default(), args.join(" "), o["about"].as_str().unwrap_or_default());
        }
        return Ok(());
    };
    let args = arguments(&a.args, || {
        let mut s = String::new();
        std::io::stdin().read_to_string(&mut s)?;
        Ok(s)
    })?;
    let mut resp = agent.post(&format!("{base}/api/op/{op}")).header("authorization", &auth).send_json(&args).with_context(|| format!("cannot reach {base}"))?;
    let status = resp.status();
    if resp.headers().get("content-type").and_then(|v| v.to_str().ok()) == Some("image/png") {
        let bytes = resp.body_mut().with_config().limit(20 * 1024 * 1024).read_to_vec()?;
        let out = a.out.clone().unwrap_or_else(|| PathBuf::from(format!("{op}.png")));
        std::fs::write(&out, bytes).with_context(|| format!("cannot write {}", out.display()))?;
        println!("{}", out.display());
        return Ok(());
    }
    let v: Value = resp.body_mut().read_json().with_context(|| format!("unexpected answer ({status})"))?;
    if !status.is_success() {
        bail!("{} ({status})", v["error"].as_str().unwrap_or("failed"));
    }
    println!("{}", serde_json::to_string_pretty(&v)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn arguments_from_a_shell() {
        let s = |a: &[&str]| arguments(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>(), || Ok(r#"{"key": "x"}"#.into()));
        assert_eq!(
            s(&["key=work.open", "value=12", "label=Open PRs", "lines=[\"a\",\"b\"]", "trash=true", "text=007 = seven"]).unwrap(),
            json!({ "key": "work.open", "value": 12, "label": "Open PRs", "lines": ["a", "b"], "trash": true, "text": "007 = seven" })
        );
        assert_eq!(s(&[]).unwrap(), json!({}));
        assert_eq!(s(&[r#"{"id": "p", "mode": "own"}"#]).unwrap(), json!({ "id": "p", "mode": "own" }));
        assert_eq!(s(&["-"]).unwrap(), json!({ "key": "x" }));
        assert!(s(&["novalue"]).is_err() && s(&["[1]"]).is_err());
    }
}
