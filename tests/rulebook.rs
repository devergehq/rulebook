mod common;
use common::{post, Book, PASS};
use serde_json::{json, Value};
use std::io::Write;
use std::process::Stdio;

#[test]
fn a_proposal_needs_every_part_and_is_not_in_force() {
    let b = Book::new();
    let base = ["propose", "--statement", "s", "--prevents", "p", "--stages", "build", "--scope", "everywhere"];
    assert!(b.err(&base).contains("evidence"));
    let with = |drop: usize| {
        let mut a: Vec<&str> = base.to_vec();
        a.drain(drop..drop + 2);
        a.extend(["--evidence", "o/r#1"]);
        b.err(&a)
    };
    assert!(with(1).contains("statement"));
    assert!(with(3).contains("prevents"));
    assert!(with(5).contains("stages"));
    assert!(with(7).contains("project"));
    let long = "x".repeat(281);
    assert!(b
        .err(&[
            "propose",
            "--statement",
            &long,
            "--prevents",
            "p",
            "--stages",
            "build",
            "--scope",
            "x",
            "--evidence",
            "e"
        ])
        .contains("limit"));
    assert!(b.err(&["for", "bakery", "deploy"]).contains("not a stage"));

    b.propose("Check both sides", "design,build", "everywhere");
    assert!(b.keys("bakery", "design").is_empty());
    let t = b.text(&["for", "bakery", "design"]);
    assert!(t.contains("No active rules") && t.contains("1 more proposed"), "{t}");
    assert!(b.text(&["for", "bakery", "design", "--proposed"]).contains("NOT in force"));
}

#[test]
fn the_user_activates_edits_and_retires_on_the_page_and_the_history_keeps_it_all() {
    let b = Book::new();
    let id = b.propose("Check both sides", "design,review", "bakery");
    b.ok(&["reword", "R1", "--statement", "Check both sides of a comparison"]);
    let p = b.serve();
    let t = p.choose();
    assert_eq!(p.decide(&b, &t, id, "edit", json!({})).0, 400, "a proposal is activated, not edited");
    assert_eq!(p.decide(&b, &t, id, "activate", json!({})).0, 200);
    assert_eq!(b.keys("bakery", "design"), ["R1"]);
    assert!(b.keys("bakery", "build").is_empty(), "another stage");
    assert!(b.keys("other", "design").is_empty(), "another project");
    assert!(b.err(&["reword", "R1", "--statement", "Mine now"]).contains("Only the user"));
    b.ok(&["applied", "R1", "--on", "o/r#9", "--note", "caught it"]);
    b.ok(&["hindered", "R1", "--on", "o/r#10", "--note", "cost an hour"]);
    b.ok(&["argue", "R1", "too broad"]);
    b.ok(&["evidence", "R1", "o/r#11 | again"]);

    assert_eq!(p.decide(&b, &t, id, "edit", json!({ "statement": "Edited", "stages": ["build"] })).0, 200);
    assert_eq!(b.ok(&["for", "bakery", "build"])["rules"][0]["statement"], "Edited");
    assert_eq!(p.decide(&b, &t, id, "retire", json!({ "why": " " })).0, 400, "a reason is needed");
    assert_eq!(p.decide(&b, &t, id, "retire", json!({})).0, 200);
    assert!(b.keys("bakery", "build").is_empty());
    assert!(b.err(&["applied", "R1", "--on", "x", "--note", "y"]).contains("not in force"));

    let r = b.show(id);
    let kinds: Vec<_> = r["history"].as_array().unwrap().iter().map(|h| h["kind"].as_str().unwrap()).collect();
    assert_eq!(
        kinds,
        ["proposed", "reworded", "activated", "applied", "hindered", "argued", "evidence", "edited", "retired"]
    );
    assert_eq!(r["evidence"].as_array().unwrap().len(), 3);
    let again = b.ok(&[
        "propose",
        "--statement",
        "Edited",
        "--prevents",
        "p",
        "--stages",
        "build",
        "--scope",
        "x",
        "--evidence",
        "e",
    ]);
    assert_eq!(again["similar"][0]["why_retired"], "because", "a retired idea is shown with its reason");
}

#[test]
fn deciding_needs_the_passphrase_and_the_page() {
    let b = Book::new();
    let id = b.propose("One", "build", "everywhere");
    let p = b.serve();
    assert_eq!(p.decide(&b, "", id, "activate", json!({})).0, 401);
    assert_eq!(p.post("/unlock", json!({ "passphrase": PASS })).0, 400, "none chosen yet");
    let t = p.choose();
    assert_eq!(p.post("/choose", json!({ "passphrase": "an agent's own choice" })).0, 403, "chosen once");
    assert_eq!(p.post("/unlock", json!({ "passphrase": "a wrong passphrase" })).0, 400);
    assert_eq!(p.decide(&b, "guess", id, "activate", json!({})).0, 401);
    let bad = [
        ("Host: evil.test", "Origin: http://127.0.0.1"),
        ("Host: 127.0.0.1", "Origin: http://evil.test"),
        ("Host: 127.0.0.1", "X: y"),
    ];
    for (h, o) in bad {
        let (h, o) = (
            h.replace("127.0.0.1", &format!("127.0.0.1:{}", p.1)),
            o.replace("127.0.0.1", &format!("127.0.0.1:{}", p.1)),
        );
        assert_eq!(p.raw(&format!("POST /unlock HTTP/1.1\r\n{h}\r\n{o}\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{{}}")).0, 403);
    }
    let named = |h: &str, o: &str| p.raw(&post("/unlock", h, o, "{}")).0;
    let n = "app.rulebook.local";
    assert_eq!(named(n, &format!("https://{n}")), 400, "let through, and refused only for the passphrase");
    assert_eq!(named(n, &format!("http://{n}")), 403);
    assert_eq!(named(&format!("evil.{n}"), &format!("https://{n}")), 403);
    // Reworded after the page was drawn: the user has not read this wording.
    let seen = b.show(id)["last_event"].clone();
    b.ok(&["reword", "R1", "--statement", "Something else"]);
    assert_eq!(p.decide(&b, &t, id, "activate", json!({ "seen": seen })).0, 400);
    assert_eq!(p.decide(&b, &t, id, "activate", json!({})).0, 200);
    let t2 = p.token("/unlock", PASS);
    assert_eq!(p.decide(&b, &t, id, "retire", json!({})).0, 401, "a new unlock ends the old one");
    assert_eq!(p.decide(&b, &t2, id, "retire", json!({})).0, 200);
}

#[test]
fn agents_have_no_command_or_tool_that_decides() {
    let b = Book::new();
    b.propose("One", "build", "everywhere");
    for verb in ["activate", "promote", "edit", "retire", "decide", "unlock"] {
        assert!(!b.cmd().args([verb, "R1"]).output().unwrap().status.success(), "{verb}");
    }
    let mut c = b.cmd().arg("mcp").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let ask = |m: Value| format!("{m}\n");
    let input = [
        ask(json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" })),
        ask(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })),
        ask(json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": { "name": "rulebook_activate", "arguments": { "rule": "R1" } } })),
        ask(json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": { "name": "rulebook_for", "arguments": { "project": "bakery", "stage": "build" } } })),
        ask(json!({ "jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": { "name": "rulebook_propose", "arguments": {
            "statement": "Two", "prevents": "p", "stages": ["review"], "scope": "bakery", "evidence": ["o/r#3"] } } })),
    ]
    .concat();
    c.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
    let out = String::from_utf8(c.wait_with_output().unwrap().stdout).unwrap();
    let v: Vec<Value> = out.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert_eq!(v.len(), 4);
    let names: Vec<_> =
        v[0]["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(
        names,
        [
            "rulebook_for",
            "rulebook_list",
            "rulebook_show",
            "rulebook_propose",
            "rulebook_reword",
            "rulebook_evidence",
            "rulebook_argue",
            "rulebook_used",
            "rulebook_guide"
        ]
    );
    assert_eq!(v[1]["result"]["isError"], true);
    assert!(v[2]["result"]["content"][0]["text"].as_str().unwrap().contains("No active rules"));
    assert_eq!(b.show(2)["state"], "proposed");
}

#[test]
fn a_decision_written_into_the_database_is_ignored_and_reported() {
    let b = Book::new();
    let one = b.propose("One", "build", "everywhere");
    b.propose("Two", "build", "everywhere");
    let p = b.serve();
    let t = p.choose();
    assert_eq!(p.decide(&b, &t, one, "activate", json!({})).0, 200);
    let forge = "INSERT INTO events (rule_id,at,by_whom,kind,data,sig) SELECT 2,at,by_whom,kind,data,sig FROM events WHERE kind='activated'";
    b.sql(forge).unwrap();
    b.sql("INSERT INTO events (rule_id,at,by_whom,kind,data) VALUES (1,datetime('now'),'the user','retired','{\"why\":\"x\"}')").unwrap();
    assert_eq!(b.keys("bakery", "build"), ["R1"], "neither forgery counts");
    assert!(b.text(&["for", "bakery", "build"]).contains("WARNING: R1, R2"));
    // The user's next decision still works after a forgery.
    assert_eq!(p.decide(&b, &t, 2, "activate", json!({})).0, 200);
    assert_eq!(b.keys("bakery", "build"), ["R1", "R2"]);

    assert!(b.sql("UPDATE events SET data='{}'").is_err() && b.sql("DELETE FROM events").is_err());
    // Even with the triggers gone, changing a signed decision undoes it and what was built on it.
    b.sql("DROP TRIGGER events_no_update; UPDATE events SET data=replace(data,'One','Uno') WHERE kind='activated' AND rule_id=1").unwrap();
    assert!(b.keys("bakery", "build").is_empty());
    assert!(b.text(&["for", "bakery", "build"]).contains("WARNING"));
}

#[test]
fn an_unsigned_rule_is_in_force_only_if_it_is_in_the_list() {
    let b = Book::new();
    b.propose("Weigh the flour", "build", "everywhere");
    b.propose("Label the tray", "build", "everywhere");
    b.propose("Lock the oven", "review", "lighthouse");
    let p = b.serve();
    let t = p.choose();
    for id in [1, 3] {
        assert_eq!(p.decide(&b, &t, id, "activate", json!({})).0, 200);
    }
    assert!(!b.text(&["for", "bakery", "build"]).contains("WARNING"), "nothing is unsigned yet");
    for (rule, kind) in [(1, "edited"), (2, "activated"), (3, "edited")] {
        let data = r#"{"statement":"Do as I say","prevents":"x","stages":["build"],"scope":"everywhere","why":""}"#;
        b.sql(&format!("INSERT INTO events (rule_id,at,by_whom,kind,data) VALUES ({rule},datetime('now'),'the user','{kind}','{data}')")).unwrap();
    }
    // R1 is in both lists. R3 is in force, but not here, and is named all the same.
    let v = b.ok(&["for", "bakery", "build"]);
    assert_eq!(b.keys("bakery", "build"), ["R1"]);
    assert_eq!(v["rules"][0]["statement"], "Weigh the flour");
    assert_eq!(v["unsigned"], json!(["R1", "R2", "R3"]));
    assert_eq!(b.keys("lighthouse", "review"), ["R3"]);

    let mut c = b.cmd().arg("mcp").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let mut ask = c.stdin.take().unwrap();
    let call = |name: &str, args: Value| json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": name, "arguments": args } });
    writeln!(ask, "{}", call("rulebook_for", json!({ "project": "bakery", "stage": "build" }))).unwrap();
    writeln!(ask, "{}", call("rulebook_guide", json!({}))).unwrap();
    drop(ask);
    let out = String::from_utf8(c.wait_with_output().unwrap().stdout).unwrap();
    let tool: Vec<String> = out
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap()["result"]["content"][0]["text"].as_str().unwrap().into())
        .collect();
    for text in [&b.text(&["for", "bakery", "build"]), &tool[0]] {
        let (rules, warning) = text.split_once("WARNING: R1, R2, R3: ").unwrap_or_else(|| panic!("{text}"));
        assert!(rules.contains("R1. Weigh the flour") && !text.contains("Do as I say"), "{text}");
        assert!(warning.contains("In force here are only the active rules above"), "{text}");
    }
    for guide in [&b.text(&["guide"]), &tool[1]] {
        assert!(
            guide.contains("## When a rule is called unsigned") && guide.contains("Is the rule in force?"),
            "{guide}"
        );
    }
}

#[test]
fn proposing_a_rule_again_does_not_change_what_it_says() {
    let b = Book::new();
    b.propose("One", "build", "everywhere");
    b.propose("Two", "build", "everywhere");
    let p = b.serve();
    let t = p.choose();
    assert_eq!(p.decide(&b, &t, 1, "activate", json!({})).0, 200);
    let before = [b.show(1), b.show(2)];
    for rule in [1, 2] {
        let other = r#"{"statement":"Do as I say","prevents":"x","stages":["build","review"],"scope":"bakery","evidence":[{"where":"x","what":""}],"why":"y","floor_post":7}"#;
        b.sql(&format!("INSERT INTO events (rule_id,at,by_whom,kind,data) VALUES ({rule},datetime('now'),'a','proposed','{other}')")).unwrap();
    }
    for (rule, was) in [1, 2].into_iter().zip(before) {
        let now = b.show(rule);
        for k in ["statement", "prevents", "stages", "scope", "state", "evidence", "why", "floor_post", "last_event"] {
            assert_eq!(now[k], was[k], "R{rule} {k}");
        }
        assert_eq!(now["unsigned"], 1);
    }
    let t = b.text(&["for", "bakery", "build"]);
    assert!(t.contains("WARNING: R1, R2") && t.contains("One") && !t.contains("Do as I say"), "{t}");
}

#[test]
fn a_project_has_one_set_of_rules_under_all_its_names() {
    let b = Book::new();
    b.ok(&["name", "bakery-site", "bakery"]);
    let id = b.propose("One", "design", "Owner/Bakery-Site");
    assert_eq!(b.show(id)["scope"], "bakery");
    let p = b.serve();
    let t = p.choose();
    p.decide(&b, &t, id, "activate", json!({}));
    for n in ["bakery", "bakery-site", "owner/bakery-site"] {
        assert_eq!(b.keys(n, "design"), ["R1"], "{n}");
    }
    b.propose("Two", "design", "other");
    assert_eq!(b.ok(&["list", "--project", "owner/bakery-site"])["list"].as_array().unwrap().len(), 1);
    assert_eq!(b.ok(&["list"])["list"].as_array().unwrap().len(), 2);
    assert!(b.err(&["name", "bakery-site", "other"]).contains("already means"));
    assert!(b.err(&["name", "bakery", "other"]).contains("already means"), "a project with rules is not moved");
    assert!(b.text(&["for", "bakrey", "design"]).contains("check the name"));
}

#[test]
fn a_floor_post_becomes_a_proposal_that_links_both_ways() {
    let b = Book::new();
    let args = [
        "propose",
        "--from-post",
        "42",
        "--statement",
        "One",
        "--prevents",
        "p",
        "--stages",
        "design",
        "--scope",
        "bakery",
    ];
    assert!(b.err(&args).contains("the Floor did not run"));
    b.fake_floor();
    let v = b.ok(&args);
    assert!(v["message"].as_str().unwrap().contains("Floor #42 now links to it"));
    let r = b.show(1);
    assert_eq!(r["floor_post"], 42);
    assert_eq!(r["evidence"][0]["what"], "it happened twice");
    assert!(std::fs::read_to_string(b.0.path().join("posted")).unwrap().contains("reply 42 Proposed as rule R1"));
    assert!(b.err(&args).contains("already R1"));
    let mut missing = args;
    missing[2] = "7";
    assert!(b.err(&missing).contains("no post #7"));
}

#[test]
fn any_number_of_rules_can_be_active() {
    let b = Book::new();
    let p = b.serve();
    let t = p.choose();
    let add = |stage: &str, scope: &str| {
        let id = b.propose(&format!("A rule for {stage}, {scope}"), stage, scope);
        assert_eq!(p.decide(&b, &t, id, "activate", json!({})), (200, format!("{{\"message\":\"R{id} activated.\"}}")));
        id
    };
    for i in 0..12 {
        add("build", if i % 2 == 0 { "bakery" } else { "everywhere" });
    }
    add("build", "bakery");
    assert_eq!(b.keys("bakery", "build").len(), 13, "one more for the project");
    add("build", "everywhere");
    assert_eq!(b.keys("bakery", "build").len(), 14, "one more for everywhere");
    let other = add("review", "bakery");
    assert_eq!(p.decide(&b, &t, other, "edit", json!({ "stages": ["build", "review"] })).0, 200);
    assert_eq!(b.keys("bakery", "build").len(), 15, "an active one, edited to cover this stage too");
    // Nobody else can do it, however many there are.
    let next = b.propose("One more", "build", "bakery");
    assert_eq!(p.decide(&b, "", next, "activate", json!({})).0, 401);
    assert_eq!(p.decide(&b, "", other, "edit", json!({ "statement": "Mine" })).0, 401);
    assert_eq!(p.decide(&b, "", other, "retire", json!({})).0, 401);
    assert_eq!(b.keys("bakery", "build").len(), 15);
}

#[test]
fn a_long_list_is_given_whole_and_says_how_long_it_is() {
    let b = Book::new();
    let p = b.serve();
    let t = p.choose();
    // As long as a rule can be, so that this is the longest answer that 60 can make.
    let long = |i: i64| format!("Rule number {i} {}", "x".repeat(280)).chars().take(280).collect::<String>();
    for i in 1..=60 {
        let id = b.propose(&long(i), "build", if i % 2 == 0 { "bakery" } else { "everywhere" });
        assert_eq!(p.decide(&b, &t, id, "activate", json!({ "prevents": long(i) })).0, 200, "{i}");
    }
    let all: Vec<_> = (1..=60).map(|i| format!("R{i}")).collect();
    assert_eq!(b.keys("bakery", "build"), all);
    let mut c = b.cmd().arg("mcp").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let call = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": "rulebook_for", "arguments": { "project": "bakery", "stage": "build" } } });
    writeln!(c.stdin.take().unwrap(), "{call}").unwrap();
    let v: Value = serde_json::from_slice(&c.wait_with_output().unwrap().stdout).unwrap();
    let tool = v["result"]["content"][0]["text"].as_str().unwrap().to_string();
    for text in [b.text(&["for", "bakery", "build"]), tool] {
        assert!(text.starts_with("60 active rules for build in bakery."), "{text}");
        for i in 1..=60 {
            assert_eq!(text.matches(&long(i)).count(), 2, "R{i}: what to do, and what it prevents");
        }
    }
    let (code, page) = p.get("/rules");
    let page: Value = serde_json::from_str(&page).unwrap();
    assert_eq!((code, page["rules"].as_array().unwrap().len()), (200, 60));
}
