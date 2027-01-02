//! Turns a result into the text agents read, for both the command line and MCP.
use serde_json::Value;

fn t<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}

fn rows<'a>(v: &'a Value, k: &str) -> impl Iterator<Item = &'a Value> {
    v[k].as_array().into_iter().flatten()
}

fn stages(r: &Value) -> String {
    rows(r, "stages").filter_map(Value::as_str).collect::<Vec<_>>().join(", ")
}

/// Who wrote it, and on which Mac if that is known.
fn by(v: &Value) -> String {
    let on = v["from"]["mac"].as_str().map(|m| format!(" on {m}")).unwrap_or_default();
    format!("{}{on}", t(v, "by"))
}

/// How the caller reaches the rulebook. An answer names only what the caller can use.
#[derive(Clone, Copy, PartialEq)]
pub enum By {
    Command,
    Tool,
}

pub fn text(v: &Value, by: By) -> String {
    let mut out = Vec::new();
    if let Some(m) = v["message"].as_str() {
        out.push(m.to_string());
    }
    if rows(v, "similar").next().is_some() {
        out.push("\nSimilar rules already here. If yours is the same, add your evidence to that one instead:".into());
        out.extend(rows(v, "similar").map(|r| {
            let why = r["why_retired"].as_str().map(|w| format!(" Retired because: {w}")).unwrap_or_default();
            format!("{} ({}) {}{why}", t(r, "key"), t(r, "state"), t(r, "statement"))
        }));
    }
    if v["read"] == true {
        reading(v, by, &mut out);
    }
    if v["list"].is_array() {
        if rows(v, "list").next().is_none() {
            out.push("No rules.".into());
        }
        out.extend(rows(v, "list").map(|r| {
            format!(
                "{:<4} {:<8} {} · {}\n     {}",
                t(r, "key"),
                t(r, "state"),
                t(r, "scope"),
                stages(r),
                t(r, "statement")
            )
        }));
    }
    if v["rule"].is_object() {
        full(&v["rule"], &mut out);
    }
    out.join("\n")
}

fn line(r: &Value, project: &str) -> String {
    let own = if t(r, "scope") == project { " (this project)" } else { "" };
    format!("{}{own}. {}\n    Prevents: {}", t(r, "key"), t(r, "statement"), t(r, "prevents"))
}

fn reading(v: &Value, by: By, out: &mut Vec<String>) {
    let (project, stage) = (t(v, "project"), t(v, "stage"));
    let n = rows(v, "rules").count();
    match n {
        0 => out.push(format!("No active rules for {stage} in {project}.")),
        // How many, so that whoever reads only a part of a long list can tell.
        1 => out.push(format!("1 active rule for {stage} in {project}. Follow it, or say why it does not fit:")),
        _ => out.push(format!("{n} active rules for {stage} in {project}. Follow them, or say why one does not fit:")),
    }
    out.extend(rows(v, "rules").map(|r| line(r, project)));
    if v["known_project"] == false {
        out.push(format!("No rule is only for `{project}`, which is normal: rules for everywhere still apply. If you expected one, check the name."));
    }
    let unsigned: Vec<_> = rows(v, "unsigned").filter_map(Value::as_str).collect();
    if !unsigned.is_empty() {
        out.push(format!(
            "WARNING: {}: the history has an entry without a valid signature from the user, and that entry was ignored. \
             In force here are only the active rules above, as they are worded there. Tell the user. The guide says more.",
            unsigned.join(", ")
        ));
    }
    if v["proposed"].is_array() {
        if rows(v, "proposed").next().is_some() {
            out.push("\nProposed, NOT in force. The user has not decided:".into());
            out.extend(rows(v, "proposed").map(|r| line(r, project)));
        }
    } else if v["waiting"].as_i64() > Some(0) {
        let how = if by == By::Tool { "`proposed`" } else { "--proposed" };
        out.push(format!("{} more proposed and waiting for the user ({how} shows them).", v["waiting"]));
    }
    if n > 0 {
        let how = match by {
            By::Command => "`rulebook applied` or `rulebook hindered R<n> --on <work> --note <what>`",
            By::Tool => "record it with `rulebook_used`",
        };
        out.push(format!("If one changes what you do, or gets in the way: {how}."));
    }
}

fn full(r: &Value, out: &mut Vec<String>) {
    out.push(format!("{} · {} · {} · {}", t(r, "key"), t(r, "state"), t(r, "scope"), stages(r)));
    out.push(t(r, "statement").into());
    out.push(format!("Prevents: {}", t(r, "prevents")));
    if !t(r, "why").is_empty() {
        out.push(format!("Why a rule: {}", t(r, "why")));
    }
    for (key, title) in
        [("evidence", "EVIDENCE"), ("arguments", "ARGUMENTS"), ("applied", "APPLIED"), ("hindered", "GOT IN THE WAY")]
    {
        if rows(r, key).next().is_none() {
            continue;
        }
        out.push(format!("\n{title}"));
        out.extend(rows(r, key).map(|e| match key {
            "evidence" => {
                format!("- {}{}{}", t(e, "where"), if t(e, "what").is_empty() { "" } else { ": " }, t(e, "what"))
            }
            "arguments" => format!("- {}: {}", by(e), t(e, "text")),
            _ => format!("- {}: {} ({})", t(e, "on"), t(e, "note"), by(e)),
        }));
    }
    out.push("\nHISTORY".into());
    out.extend(rows(r, "history").map(|h| {
        let bad = if h["unsigned"] == true { "  NOT SIGNED BY THE USER, IGNORED" } else { "" };
        let why = h["data"]["why"].as_str().filter(|w| !w.is_empty()).map(|w| format!(": {w}")).unwrap_or_default();
        format!("{} UTC  {} by {}{why}{bad}", t(h, "at"), t(h, "kind"), by(h))
    }));
}
