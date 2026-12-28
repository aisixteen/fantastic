use super::*;
use crate::dialect::written::{
    call as written_call, closer, opener, read_in, send_call, xml_block, xml_open_of,
    xml_param_open, NATIVE_ID,
};
use crate::grammar::Grammar;
use serde_json::json;

/// A real source file: quotes, escapes, raw strings, generics, unicode, comments.
const RUST_FILE: &str = r##"//! Decimal — «exact» arithmetic ✓
use std::{fmt, ops::Add};

/// A "decimal" with a sign.
#[derive(Debug, Clone, PartialEq)]
pub struct Decimal<T: Copy = u8> { digits: Vec<T>, neg: bool }

impl fmt::Display for Decimal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s: String = self.digits.iter().map(|d| char::from(b'0' + d)).collect();
        write!(f, "{}{}", if self.neg { "-" } else { "" }, s)?;
        let raw = r#"a "raw" \n string"#; let path = "C:\\temp\\x"; let _ = (raw, path, '\'', "\t\u{1F600}");
        Ok(())
    }
}
"##;

/// One SEARCH/REPLACE hunk, as the file agent's `edit` takes it.
const EDIT_ONE: &str = r#"<<<<<<< SEARCH
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
=======
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}{}", if self.neg { "-" } else { "" }, self.0) // "signed"
>>>>>>> REPLACE
"#;

/// Three hunks over two files, in `edits` order.
const EDIT_MANY: &str = r#"<<<<<<< SEARCH
def a(x):
    return x
=======
def a(x: int) -> int:
    return x * 2  # "doubled"
>>>>>>> REPLACE
<<<<<<< SEARCH
print('a', a(1))
=======
print(f"a={a(1)!r}\t\\n")
>>>>>>> REPLACE
<<<<<<< SEARCH
use std::ops::Add;
=======
use std::ops::{Add, Sub};
>>>>>>> REPLACE
"#;

/// A doc that SHOWS call markup of several dialects (it must stay text, never a call).
fn calls_doc() -> String {
    let shown: Vec<String> = ["qwen3coder", "gemma4", "glm47"]
        .iter()
        .map(|id| written_call(id, "send", json!({"routing": {}})))
        .collect();
    format!("How to call:\n{{\"name\":\"send\",\"arguments\":{{}}}}\n{}\n```json\n{{\"a\": [1, 2]}}\n```\n", shown.join("\n"))
}

/// The open and close markers of a `gemma4` call, cut from one it writes.
fn gemma_markers() -> (String, String) {
    let w = written_call("gemma4", "stop", json!({"reason": "why"}));
    let open = w[..w.find("call:").expect("a call marker")].to_string();
    let close = w[w.rfind('}').expect("a body") + 1..].to_string();
    (open, close)
}

const PY_FILE: &str = r#"#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""Digest tool — "exact" ✓. Triple ''' quotes inside: '''x'''."""
import hashlib, re, sys

PAT = re.compile(r"^(?P<k>\w+)=(?P<v>[^\s#]*)\s*(#.*)?$")  # \d \w \\ \"

def digest(token: str) -> str:
    return hashlib.sha256(token.encode("utf-8")).hexdigest()

def main(argv):
    print(f"{argv[1]!r:>12} -> {digest(argv[1])}\t{{literal braces}}\n", end="")
    msg = 'it\'s a "mixed" string\\n and a \x00 NUL escape and \u2028 sep'
    assert msg, "never </call> or ``` here"
    return 0

if __name__ == "__main__":
    sys.exit(main(sys.argv))
"#;

const SH_FILE: &str = "#!/bin/sh\nset -eu\nname=\"${1:-world}\"\ncat <<'EOF' > /tmp/out.txt\nhello $name `date` $(whoami) \\n \\\\ \"q\" 'q'\nEOF\nfor f in *.rs; do grep -n 'fn \\(main\\|test\\)' \"$f\" | sed -e 's/\\t/ /g'; done 2>&1 | tail -n +1\nprintf '%s\\n' \"done: $?\" # no trailing newline";

const HTML_FILE: &str = r#"<!doctype html>
<html lang="uk"><head><meta charset="utf-8"><title>A &amp; B &lt;ok&gt;</title>
<style>a[href^="http"]::after{content:"\2197"}</style></head>
<body onload="init('x\'y')"><!-- a comment with </call> and -->
<script type="module">
const s = `tpl ${1 + 1} </script` + `>`; const re = /<\/?\w+[^>]*>/g;
fetch("/api?q=" + encodeURIComponent('a&b="c"')).then(r => r.json());
</script>
<![CDATA[ raw ]]><pre>
  indented   text
</pre></body></html>
"#;

const MD_FILE: &str = "---\ntitle: \"Notes: a 'test'\"\ntags: [a, b]\n---\n\n# Heading\n\n| a | b |\n|---|---|\n| `x|y` | **bold** |\n\n````markdown\n```json\n{\"nested\": \"fence\"}\n```\n````\n\n> quote\n\n- [ ] task\n\n    indented code\n\nTrailing spaces  \nhard break. Line ending with backslash\\\n\u{2028}\n";

const YAML_BUNDLE: &str = "base: py_agent\nverbs:\n  sha256:\n    doc: \"Hex SHA-256 of `text`: 64 chars, e.g. 'e3b0...'\"\n    schema:\n      type: object\n      required: [text]\n      properties:\n        text: {type: string, minLength: 1}\n        salt: {type: string, pattern: '^[0-9a-f]{0,16}$'}\n      additionalProperties: false\n";

/// A diff about diffs: hunk text holds conflict markers and an 8-chevron opener.
const EDIT_MARKERS: &str = "<<<<<<<< SEARCH docs/merge notes.md\nResolve with:\n<<<<<<< ours\n=======\n>>>>>>> theirs\n=======\nResolve with:\n<<<<<<< SEARCH\nx\n=======\ny\n>>>>>>> REPLACE\n>>>>>>>> REPLACE\n";

const EDIT_DELETE: &str =
    "<<<<<<< SEARCH\n    // TODO: remove (see #12)\n    legacy();\n=======\n>>>>>>> REPLACE\n";

const PEM: &str = "-----BEGIN PRIVATE KEY-----\nMIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQC7Zm+/aB1+xYz8\nq9Kk3J/2sQ==\n-----END PRIVATE KEY-----\n";

/// A corpus of OUR calls: simple and complex routing, every JSON type, hostile text, several per turn.
fn corpus() -> Vec<(String, Vec<Call>)> {
    let c = |n: &str, a: Value| Call {
        name: n.into(),
        arguments: a,
    };
    let rt = |t: &str| json!({"target_id": t});
    let payloads = vec![
        json!({"type":"read","path":"tests/decimal.rs","offset":200,"limit":140}),
        json!({"type":"reflect","tier":"detailed"}),
        json!({"type":"write","path":"src/lib.rs","bytes":"use std::ops::Add;\n\n#[derive(Debug)]\npub struct Decimal { digits: Vec<u8>, neg: bool }\n"}),
        json!({"type":"edit","path":"src/lib.rs","old":"a < b && c > d","new":"a <= b || \"x\" == 'y'"}),
        json!({"type":"start","command":"cargo","args":["test","--","--include-ignored"]}),
        json!({"type":"tail","job_id":7,"n":null,"follow":true,"ratio":0.25,"neg":-3}),
        json!({"type":"persist_record","id":"cell_1","record":{"x":10,"y":-2.5,"tags":["a","b"],"meta":{}}}),
        json!({"type":"send","text":"Привіт ✓ 😀 «quotes» \t tab\nnew line"}),
        json!({"type":"grep","pattern":"fn \\w+\\(","glob":"**/*.rs"}),
        json!({"type":"note","text":"","empty_list":[],"empty_obj":{},"zero":0,"no":false}),
        json!({"type":"big","text":"x".repeat(4000)}),
        // numbers as written: past u64, an exponent, a fraction
        serde_json::from_str::<Value>(
            r#"{"type":"nums","big":12345678901234567890,"exp":1e20,"frac":1.5,"neg":-7}"#,
        )
        .expect("numbers"),
        // FILE TEXT inside the JSON (owner, 2026-12-03): real files, escaped, every hazard
        json!({"type":"write","path":"src/main.rs","bytes":RUST_FILE}),
        json!({"type":"write","path":"docs/calls.md","bytes":calls_doc()}),
        json!({"type":"write","path":"win.txt","bytes":"line1\r\nline2\r\n\ttabbed \\ backslash \\n not-a-newline {{ jinja }} {% raw %} ${shell} `tick`"}),
        json!({"type":"write","path":"data.json","bytes":"{\"k\": \"v\", \"n\": [1, 2.5, null, true], \"s\": \"quote \\\" in\"}\n"}),
        json!({"type":"patch","path":"src/lib.rs","edits":[{"old":"fn a() {}\n","new":"fn a() -> &'static str { \"</call>\" }\n"}]}),
        json!({"type":"write","path":"big.rs","bytes":RUST_FILE.repeat(40)}),
        // THE FILE AGENT'S REAL EDIT: a transaction, its hunks as SEARCH/REPLACE blocks in `bytes`
        json!({"type":"edit","edits":[{"path":"src/lib.rs","hunks":1}],"bytes":EDIT_ONE}),
        json!({"type":"edit","edits":[{"path":"a.py","hunks":2,"if_match":"sha256:9f2c"},{"path":"src/lib.rs","hunks":1}],"bytes":EDIT_MANY}),
        json!({"type":"append","path":"log.txt","bytes":"2026-12-03 ok \"done\"\n"}),
        json!({"type":"write","path":"tools/digest.py","bytes":PY_FILE}),
        json!({"type":"write","path":"scripts/run it.sh","bytes":SH_FILE}),
        json!({"type":"write","path":"site/index.html","bytes":HTML_FILE}),
        json!({"type":"write","path":"docs/notes.md","bytes":MD_FILE}),
        json!({"type":"write","path":".fantastic/bundles/sha/bundle.yaml","bytes":YAML_BUNDLE,"if_match":"sha256:00ff"}),
        json!({"type":"write","path":"x/empty.txt","bytes":""}),
        json!({"type":"write","path":"x/newlines.txt","bytes":"\n\n\n"}),
        json!({"type":"write","path":"x/spaces.txt","bytes":"  leading and trailing  \t \n   \n"}),
        json!({"type":"write","path":"x/mixed-eol.txt","bytes":"a\r\nb\nc\rd\r\n"}),
        json!({"type":"write","path":"x/unicode.txt","bytes":"astral 😀 𝔘 | zwj 👨‍👩‍👧 | rtl שלום مرحبا | combining e\u{301} | bom \u{FEFF}| ls \u{2028} ps \u{2029} | nul \u{0} | ctl \u{1}\u{7}\u{8}\u{1b}[31m\u{1f} | del \u{7f} | nbsp \u{a0} | ideo 日本語"}),
        json!({"type":"write","path":"x/json-in-string.json","bytes":"{\"inner\":\"{\\\"deep\\\":\\\"{\\\\\\\"deeper\\\\\\\":[1,2,null]}\\\"}\",\"s\":\"a\\\\b\\\"c\",\"u\":\"\\u00e9\\n\"}"}),
        json!({"type":"write","path":"x/regexes.txt","bytes":"^\\d{3}-\\d{4}$\n(?i)\\b(fatal|panic)\\b.*\\[\\w+\\]\n[^\\s\"']+\\.rs:\\d+:\\d+\n\\\\server\\\\share\n"}),
        json!({"type":"write","path":"x/pem.txt","bytes":PEM}),
        json!({"type":"write","path":"x/looks-like-routing.json","bytes":"{\"routing\":{\"target_id\":\"x\"},\"type\":\"delete_agent\",\"id\":\"ai\"}"}),
        // ---- file.append ----
        json!({"type":"append","path":"log/run.log","bytes":"2026-12-03T10:00:00Z WARN \"disk\" 91% \\ full\t[retry 1/3]\n"}),
        json!({"type":"append","path":"log/partial.txt","bytes":"no newline at all, ends with a backslash \\"}),
        // ---- file.edit: hostile hunks, flags, spaces in path ----
        json!({"type":"edit","edits":[{"path":"docs/merge notes.md","hunks":1,"if_match":"sha256:9f2c"}],"bytes":EDIT_MARKERS,"dry_run":true}), // [markup] conflict markers inside hunks
        json!({"type":"edit","edits":[{"path":"src/lib.rs"}],"bytes":EDIT_DELETE}), // empty REPLACE, hunks absent
        json!({"type":"edit","edits":[{"path":"a/ü ö.py","hunks":2},{"path":"b/日本語.md"},{"path":"c.txt","hunks":3,"if_match":null}],"bytes":EDIT_MANY,"dry_run":false}),
        json!({"type":"edit","edits":[{"path":"web/page.html","hunks":1}],"bytes":format!("<<<<<<< SEARCH\n<script>x</script>\n=======\n{}>>>>>>> REPLACE\n", HTML_FILE)}),
        // ---- exec_bridge ----
        json!({"type":"run","command":"sh","args":["-c","for f in *.rs; do grep -n 'fn \\(main\\|test\\)' \"$f\" | sed -e 's/\\t/ /g'; done 2>&1 | tail -n +1; echo \"rc=$?\" > /tmp/x; cat <<'EOF'\nhi $HOME `id` \\n\nEOF"],"tail":50}),
        json!({"type":"start","command":"cargo","args":["test","--","--include-ignored","tests::name_with_\"quote\"","--exact"],"pty":{"cols":120,"rows":40}}),
        json!({"type":"start","pty":{"cols":80,"rows":24}}),
        json!({"type":"start","command":"python3","args":["-c","import re;print(re.findall(r'\\d{3}\\s*\"([^\"]+)\"', input()))","","  "]}),
        json!({"type":"write","job_id":7,"data":"\u{1b}[A\r"}),
        json!({"type":"write","job_id":7,"bytes":"line one\nline two with \u{3} ctrl-c and \u{1b}[200~pasted\ntext\u{1b}[201~\n"}),
        json!({"type":"paste_image","job_id":7,"data":"iVBORw0KGgo=".repeat(3000),"mime":"png"}),
        json!({"type":"grep","job_id":7,"pattern":"(?i)\\b(fatal|panic)\\b.*\\d{3}","lines":20,"stream":"both"}),
        json!({"type":"monitor","job_id":7,"notify":"ai","pattern":"^\\[(ERR|FATAL)\\] .*\"code\":\\s*\\d+","every":5.5,"tail":10,"label":"Фатальні помилки ✓"}),
        json!({"type":"monitor","job_id":8,"notify":"ai","every":60,"tail":200}),
        json!({"type":"declare_verbs","verbs":[{"name":"sha256","description":"Hex digest of `text`; \"empty\" is refused.","input_schema":{"type":"object","required":["text"],"properties":{"text":{"type":"string","minLength":1,"pattern":"^[\\s\\S]+$"},"mode":{"enum":["hex","b64"],"default":"hex"}},"additionalProperties":false}},{"name":"noop"}]}),
        // ---- kernel: records models write ----
        json!({"type":"create_agent","handler_module":"ai_chat.tools","parent_id":"kernel_state","id":"brain",
       "can":{"$parent":{"call":["reflect"]},"files|ro":{"call":["read","list"]},"kernel":{"create":{"who":["*"],"what":"*"},"call":["ps","cancel"]},"*":{"update":["description"]}},
       "memory_store_id":"memory","context_window":131072,"temperature":0.2,"stop":["</call>","\n\n###"],"seed":-1,"top_p":1.0,
       "description":"A AI agent: one completion per send. No loop of its own.",
       "system_prompt":"You are `brain`.\n\n## Rules\n1. Reply with a call like {\"name\":\"done\",\"arguments\":{}}\n2. Never print ``` fences around calls.\n\n```json\n{\"name\":\"send\",\"arguments\":{\"routing\":{\"target_id\":\"x\"},\"type\":\"read\",\"path\":\"a\"}}\n```\n\nBraces {{ }} and {% raw %} and ${HOME} stay literal. Ukrainian: «привіт».\n"}), // [markup]
        json!({"type":"update_agent","id":"brain","can":{"files":{"call":["*"]},"$parent":{"call":["reflect","send"]}},"description":null,"temperature":0}),
        json!({"type":"update_agent","id":"brain","prices":{"m-1":{"input":3e-6,"output":1.5e-5,"cache_read":null}},"models":[]}),
        json!({"type":"delete_agent","id":"brain","keep_memory":true}),
        json!({"type":"cancel","task_id":"my-job-name"}),
        json!({"type":"cancel","task_id":"7"}), // a digit-looking STRING must not become a number
        json!({"type":"cancel","task_id":7}),
        json!({"type":"persist_blob","agent_id":"brain","name":"notes.md","content":MD_FILE}),
        json!({"type":"persist_record","record":{"id":"cell_2","parent_id":"canvas","title":"a \"cell\"","tags":[],"x":0.5,"y":-0.0,"meta":{"k":null,"nested":{"a":[[1,2],[3,[4,[5]]]]}},"note":"yaml-ish: a: b\n- c\n# d\n"}}),
        json!({"type":"reflect","name":"sha"}),
        // ---- ai chat verbs ----
        json!({"type":"send","text":format!("Look at:\n```rust\nlet s = \"</call>\"; // {{\"name\":\"stop\"}}\n```\nand `{}` plus {}x{} and {}", opener(NATIVE_ID), gemma_markers().0, gemma_markers().1, Grammar::shipped().argument_close()),"client_id":"cli","images":[{"path":"shots/a b.png"},{"image_ref":"img_01"}],"notice":false,"msg":9007199254740993i64,"re":3,"to":["a","b|c"],"call_stack":["x","y"]}), // [markup]
        json!({"type":"inquiry","text":"Delete \"prod\"?\n(y/n)","kind":"confirm","options":["yes: do it","no: abort","maybe | later"],"action":{"type":"delete_agent","id":"prod","fields":{"a":[1,{"b":null}]}},"request_id":"r-1","reply_client_id":"cli"}),
        json!({"type":"inquiry_answer","answer":"Conclusion:\n- A\n- B\n\n```\ncode\n```\n"}),
        json!({"type":"context_fold","from":12,"to":40,"summary":"Folded: the model wrote `tools/digest.py` (SHA-256), ran `sh -c \"...\"`, saw \"rc=1\" then fixed the regex \\d{3}.\n\n- file: src/lib.rs\n- next: run tests\n"}),
        json!({"type":"recall","query":"\"quoted\" and \\ back\\slash and </call> and 日本","limit":20,"before":-1}), // [markup]
        json!({"type":"grep","query":"<<<<<<< SEARCH","limit":100,"width":200,"ids":[1,2,3]}),
        json!({"type":"mark","label":"перед міграцією ✓","note":"line1\nline2","version":"v1.2.3+build.5"}),
        json!({"type":"fork_points","filter":{"label":"a|b","version":null}}),
        json!({"type":"reflect","tier":"detailed","verb":"edit","part":"schema"}),
        // ---- nested calls and other bundles ----
        json!({"type":"schedule","target":"ai","payload":{"type":"send","text":"tick \"now\"\n```\nx\n```","client_id":"cli"},"interval_seconds":3600,"fire_timeout":1.5}),
        json!({"type":"forward","target":"remote_files","payload":{"type":"write","path":"a.rs","bytes":RUST_FILE}}),
        json!({"type":"forward","target":"remote|ai","payload":{"type":"forward","target":"deeper","payload":{"type":"edit","edits":[{"path":"a"}],"bytes":EDIT_ONE}}}),
        json!({"type":"request","method":"POST","url":"https://api.example.com/v1/items?x=1&y=%20z#frag","headers":{"Content-Type":"application/json; charset=utf-8","X-Weird \"Key\"":"v\tv","Authorization":"Bearer a.b-c_d=="},"query":{"q":"a&b=c","n":3,"tags":["x","y"],"f":null},"json":{"deep":[[[[{"k":"v"}]]]],"s":"\"</call>\"","n":-0.0,"big":18446744073709551615u64},"timeout":2.5}), // [markup]
        json!({"type":"request","method":"POST","url":"http://localhost:8080/form","body":"a=1&b=%E2%9C%93&c=x+y&d=%26%3D&e=\"q\"\n","headers":{"Content-Type":"application/x-www-form-urlencoded"}}),
        json!({"type":"query","db":"main","sql":"SELECT id, \"text\" FROM rows WHERE text LIKE ? ESCAPE '\\' AND kind IN (?, ?) -- trailing; comment\n  AND meta->>'$.k' = ? OR 1=1; DROP TABLE rows;--","params":["%50\\%%","a","b",null,{"x":[1,2]},1.5,true],"limit":50}),
        json!({"type":"send","text":"Re: Звіт Q4 \u{1F4C8}\n\n> On Tue, Alex wrote:\n> > old\n> new\n\nThanks,\n-- \nAlex\n.\n..\nFrom the desk of \"A\" <a@b.c>\n","client_id":"cli"}),
        json!({"type":"set","ref":"github","fields":{"token":"ghp_a+b/c=","pem":PEM,"note":"has \"quotes\" and $dollar and `tick`"}}),
        json!({"type":"set_identity","role":null,"exposes":null}), // explicit null vs absent must survive
        json!({"type":"set_identity","exposes":["files","ai|sub"]}),
        json!({"type":"append","rows":[{"id":5,"refs":[1,2],"kind":"message","role":"user","content":[{"type":"text","text":"hi \"x\"\n</call>"},{"type":"image","image_ref":"img_01"}]},{"kind":"reply","content":"plain"}]}), // [markup]
        json!({"type":"read","after":-1,"before":null,"limit":10,"order":"desc","kinds":["message",{"kind":"fold","title":"t"}],"ids":[1,2],"from_last_kind":"clear"}),
        json!({"type":"inject","tables":{"rows":[{"id":1,"content":"a\u{0}b"}],"fold_refs":[]}}),
        json!({"type":"ask","question":"clue?","limit":3}),
        json!({"type":"get_weather","city":"Київ","units":"metric","opts":{"days":[1,2,3],"alerts":null}}),
        // ---- type confusion and shape ----
        json!({"type":"numbers","big":9007199254740993i64,"min":i64::MIN,"umax":u64::MAX,"f":1.0,"tiny":1e-7,"huge":1e300,"neg0":-0.0,"third":0.30000000000000004,"zero":0,"exp":1.5e10}),
        json!({"type":"strings_that_look_typed","a":"42","b":"null","c":"true","d":"1e5","e":"0x10","f":"{\"a\":1}","g":"[1,2]","h":"\"quoted\"","i":" 7 ","j":"-","k":"00123","l":"\u{0}"}),
        json!({"type":"hostile_keys","":1,"a b":2,"a.b":3,"a\"b":4,"$ref":"#/x","__proto__":{"x":1},"日本":5,"💥":6,"k\n":7,"A":8,"a":9}),
        json!({"type":"deep","v":(0..40).fold(json!("leaf"), |acc, i| if i % 2 == 0 { json!({"k": acc}) } else { json!([acc, null]) })}),
        json!({"type":"wide","items":(0..500).map(|i| json!({"i": i, "s": format!("item \"{i}\"")})).collect::<Vec<_>>()}),
        json!({"type":"nulls","a":null,"b":[null,null],"c":{"d":null},"e":"","f":[],"g":{},"h":[[]],"i":[{}]}),
    ];
    let routes = [
        rt("editor"),
        json!({"target_id":"6f1c2a9e|lead","via":["canvas_root","web"],"reply_to":{"agent":"w1","tag":"t-9"}}),
        rt("user/canvas_root/files"),
    ];
    let mut v: Vec<(String, Vec<Call>)> = payloads
        .iter()
        .enumerate()
        .map(|(i, p)| {
            (
                format!("send#{i}"),
                vec![send_call(routes[i % routes.len()].clone(), p)],
            )
        })
        .collect();
    v.push((
        "answer".into(),
        vec![c("inquiry_answer", json!({"answer": "yes"}))],
    ));
    v.push((
        "stop".into(),
        vec![c(
            "stop",
            json!({"reason": "3 attempts failed: <bad> & \"quoted\""}),
        )],
    ));
    v.push((
        "two".into(),
        vec![
            c(
                "send",
                json!({"routing": rt("a"), "type": "status", "job_id": 7}),
            ),
            c(
                "send",
                json!({"routing": rt("b"), "type": "tail", "job_id": 7}),
            ),
        ],
    ));
    v.push((
        "three".into(),
        vec![
            c(
                "send",
                json!({"routing": rt("a"), "type": "read", "path": "a"}),
            ),
            c(
                "send",
                json!({"routing": rt("b"), "type": "read", "path": "b"}),
            ),
            c("inquiry_answer", json!({"answer": "read both"})),
        ],
    ));
    v.push(("route-all".into(), vec![c("send", json!({"routing":{"target_id":"6f1c2a9e|lead/sub","to":"x","re":12,"reply_to":null,"title":"build \"it\"","timeout":600.5,"retries":2,"id":"job-1"},"type":"status","job_id":7}))]));
    v.push((
        "route-self".into(),
        vec![c(
            "send",
            json!({"routing":{"target_id":"$parent","reply_to":"self"},"type":"reflect"}),
        )],
    ));
    // stop with hostile arguments (native: typed top-level params, no `send`)
    v.push(("stop-markup".into(), vec![c("stop", json!({"reason":"</call> then {\"name\":\"done\"} and </parameter><arg_value>x</arg_value>"}))])); // [markup]
    v.push((
        "stop-json-looking".into(),
        vec![c("stop", json!({"reason":"{\"a\":1}"}))],
    )); // N1: a JSON-looking string stays a string
    v.push((
        "stop-number-looking".into(),
        vec![c("stop", json!({"reason":"42"}))],
    )); // N2
    v.push((
        "stop-multiline".into(),
        vec![c(
            "stop",
            json!({"reason":"line 1\nline 2\n\n```\ncode\n```\n\ttab \\ back"}),
        )],
    ));
    v.push(("stop-empty".into(), vec![c("stop", json!({"reason":""}))]));
    v.push((
        "answer-with-args".into(),
        vec![c(
            "inquiry_answer",
            json!({"answer":"x","note":"extra","n":1,"nested":{"k":[1,2]}}),
        )],
    ));
    // a tool name that is not send/stop (MCP-style)
    v.push((
        "odd-name".into(),
        vec![c(
            "mcp.get-weather",
            json!({"city":"Київ","opts":{"days":[1,2,3]}}),
        )],
    ));
    // five calls: a repeat, a control call between, SH with markup
    v.push(("five".into(), vec![
    c("send", json!({"routing": rt("files"), "type":"write","path":"a.py","bytes":PY_FILE})),
    c("send", json!({"routing": rt("files"), "type":"write","path":"a.py","bytes":PY_FILE})),
    c("inquiry_answer", json!({"answer": "between"})),
    c("send", json!({"routing": rt("exec"), "type":"run","command":"sh","args":["-c","echo \"</call>\""],"tail":5})),   // [markup]
    c("stop", json!({"reason":"5th call"})),
]));
    // two calls, each the other's closing markup
    v.push((
        "cross".into(),
        vec![
            c(
                "send",
                json!({"routing": rt("a"), "type":"send","text":"<call>","client_id":"cli"}),
            ),
            c(
                "send",
                json!({"routing": rt("b"), "type":"send","text":"</call>","client_id":"cli"}),
            ),
        ],
    )); // [markup]
        // a wide turn of twenty
    v.push(("twenty".into(), (0..20).map(|i| c("send", json!({"routing": rt(&format!("agent_{i}")), "type":"read","path":format!("f{i}.rs"),"offset":i*10,"limit":50}))).collect()));
    v
}

/// Calls a native parser does not read: it is told the tools of the grammar, so a call of
/// any other name (an MCP tool) is none.
const OUR_FORM_ONLY: [&str; 1] = ["odd-name"];

/// The corpus a dialect must carry.
fn corpus_for(id: &str) -> Vec<(String, Vec<Call>)> {
    let ours = id == "json" || id == XML_ID;
    corpus()
        .into_iter()
        .filter(|(label, _)| ours || !OUR_FORM_ONLY.contains(&label.as_str()))
        .collect()
}

/// EVERY declared dialect and the default: render each corpus call in the dialect and
/// parse it back; it must be the very call.
#[test]
fn every_dialect_round_trips_our_calls() {
    let mut bad = vec![];
    for id in ids() {
        let d = by_id(id);
        for (label, calls) in corpus_for(d.id) {
            let out = crate::dialect::written::calls_in(d, &calls)
                .and_then(|text| read_in(d, &text).map(|(_, got)| (text, got)));
            match out {
                Ok((_, got)) if got == crate::dialect::written::calls_said(d.id, &calls) => {}
                Ok((text, got)) => bad.push(format!(
                    "{} [{label}]: got {got:?}\n  text: {}",
                    d.id,
                    text.chars().take(300).collect::<String>()
                )),
                Err(e) => bad.push(format!("{} [{label}]: {e}", d.id)),
            }
        }
    }
    assert!(
        bad.is_empty(),
        "{} failures:\n{}",
        bad.len(),
        bad.join("\n")
    );
}

/// REAL MODEL IDS (ported from the old `real_ids` table): each id as a provider names it
/// (a hub path, an ollama tag, a bare name) and the dialect it is read and written in. Only
/// the families whose chat template is bundled and tested are mapped; every other id, a
/// newer version of a mapped family included, is our own form.
const REAL_IDS: &[(&str, &str)] = &[
    ("Qwen/Qwen3-8B", "qwen3"),
    ("qwen3:8b", "qwen3"),
    ("Qwen/Qwen3-30B-A3B-Instruct-2507", "qwen3"),
    ("Qwen/Qwen3-235B-A22B-Instruct-2507", "qwen3"),
    ("Qwen/Qwen3-VL-8B-Instruct", "qwen3"),
    ("qwen3-vl-30b-a3b-instruct", "qwen3"),
    ("Qwen/Qwen3-Omni-30B-A3B-Instruct", "qwen3"),
    ("Qwen/QwQ-32B", "json"),
    ("qwq:32b", "json"),
    ("Qwen/Qwen2.5-7B-Instruct", "qwen25"),
    ("qwen2.5-7b-instruct", "qwen25"),
    ("qwen2.5:7b", "qwen25"),
    ("Qwen/Qwen2.5-Coder-7B-Instruct", "qwen25"),
    ("Qwen/Qwen2.5-Coder-32B-Instruct", "qwen25"),
    ("qwen3-coder-30b", "qwen3coder"),
    ("Qwen/Qwen3-Coder-30B-A3B-Instruct", "qwen3coder"),
    ("Qwen/Qwen3-Coder-480B-A35B-Instruct", "qwen3coder"),
    ("Qwen/Qwen3-Embedding-0.6B", "qwen3"),
    ("Qwen/Qwen3-Embedding-8B", "qwen3"),
    ("Qwen/Qwen3-Reranker-0.6B", "qwen3"),
    ("qwen3-reranker-4b", "qwen3"),
    ("Qwen/Qwen2.5-VL-7B-Instruct", "qwen25"),
    ("Qwen/Qwen2.5-Omni-7B", "qwen25"),
    ("Qwen/Qwen2.5-Math-7B-Instruct", "qwen25"),
    ("deepseek-ai/DeepSeek-R1-Distill-Qwen-7B", "json"),
    ("deepseek-r1-distill-qwen-32b", "json"),
    ("Qwen/Qwen2-7B-Instruct", "json"),
    ("qwen2:7b", "json"),
    ("Qwen/Qwen1.5-7B-Chat", "json"),
    ("qwen1.5:7b", "json"),
    ("Qwen/Qwen-7B-Chat", "json"),
    ("qwen:7b", "json"),
    ("hermes-3-llama-3.1-8b", "json"),
    ("NousResearch/Hermes-3-Llama-3.1-8B", "json"),
    ("llama-3.1-8b-instruct", "json"),
    ("meta-llama/Llama-3.2-3B-Instruct", "json"),
    ("meta-llama/Llama-4-Scout-17B-16E-Instruct", "json"),
    ("gpt-oss-20b", "json"),
    ("mistral-small-3.2-24b", "json"),
    ("mistralai/Mistral-7B-Instruct-v0.3", "json"),
    ("mistralai/Mixtral-8x7B-Instruct-v0.1", "json"),
    ("mixtral-8x7b-instruct", "json"),
    ("stub", "json"),
    ("Qwen/Qwen3.5-35B-A3B", "qwen35"),
    ("Qwen/Qwen3.6-27B", "json"),
    ("Qwen/Qwen3.8-72B", "qwen38"),
    ("qwen3.8-flash-next-iq3_s", "qwen38"),
    ("nvidia/NVIDIA-Nemotron-3-Nano-30B-A3B", "json"),
    ("thinkingmachines/Inkling-Chat", "inkling"),
    ("inkling-2-mini", "inkling"),
    ("google/gemma-4-27b-it", "gemma4"),
    ("gemma-4-27b-it", "gemma4"),
    ("gemma4:12b", "gemma4"),
    ("global.amazon.ergo-1.0", "ergo"),
    ("Amazon-FMR/Ergo", "ergo"),
    ("ibm-granite/granite-3.3-8b-instruct", "granite"),
    ("deepseek-ai/DeepSeek-V3.1", "deepseek_v31"),
    ("deepseek-v3.1", "deepseek_v31"),
    ("deepseek-ai/DeepSeek-V3-0324", "deepseek_v3"),
    ("deepseek-ai/DeepSeek-V4", "json"),
    ("deepseek-ai/DeepSeek-V3.2", "json"),
    ("deepseek-ai/DeepSeek-V3.2-Exp", "json"),
    ("ibm-granite/granite-4.0-h-small", "granite"),
    ("granite-4.0-h-350m", "granite"),
    ("moonshotai/Kimi-K2.5", "json"),
    ("zai-org/GLM-4.5-Air", "glm45"),
    ("zai-org/GLM-4.6", "glm46"),
    ("zai-org/GLM-4.7-Flash", "glm47"),
    ("GLM-4.7", "glm47"),
    ("zai-org/GLM-5", "json"),
    ("stepfun-ai/step3", "json"),
    ("sbintuitions/sarashina2-8b", "json"),
    ("moonshotai/Kimi-K2-Instruct", "kimi_k2"),
    ("moonshotai/Kimi-K3", "json"),
    ("hy_v4", "json"),
    ("MiniMaxAI/MiniMax-M3", "minimax_m3"),
    ("MiniMaxAI/MiniMax-M2", "minimax_m2"),
    ("minimax-m2.5", "json"),
    ("MiniMaxAI/MiniMax-Text-01", "json"),
    ("minimax", "json"),
    ("mm-m3-mini", "json"),
    ("CohereForAI/c4ai-command-r-plus", "json"),
    ("command-a-03-2025", "json"),
    ("claude-opus", "json"),
    ("claude-sonnet-5-5", "json"),
    ("gemini-3-pro", "json"),
    ("gpt-5", "json"),
    ("", "json"),
];

#[test]
fn a_model_id_picks_its_dialect() {
    let bad: Vec<String> = REAL_IDS
        .iter()
        .filter(|(model, id)| for_model(model, None).id != *id)
        .map(|(model, id)| format!("{model}: want {id}, got {}", for_model(model, None).id))
        .collect();
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// THE REVERSE: the text a dialect renders, parsed and rendered again, is the very text
/// (history shown to the model is stable however often it is re-rendered).
#[test]
fn every_dialect_round_trips_its_own_text() {
    let mut bad = vec![];
    for id in ids() {
        let d = by_id(id);
        for (label, calls) in corpus_for(d.id) {
            // what the form does not mark is a text from the first reading on
            let calls = crate::dialect::written::calls_said(d.id, &calls);
            let r = crate::dialect::written::calls_in(d, &calls).and_then(|t1| {
                let (_, back) = read_in(d, &t1)?;
                let t2 = crate::dialect::written::calls_in(d, &back)?;
                Ok((t1, t2))
            });
            match r {
                Ok((t1, t2)) if t1 == t2 => {}
                Ok((t1, t2)) => bad.push(format!(
                    "{} [{label}]: text changed\n  1: {}\n  2: {}",
                    d.id,
                    t1.chars().take(200).collect::<String>(),
                    t2.chars().take(200).collect::<String>()
                )),
                Err(e) => bad.push(format!("{} [{label}]: {e}", d.id)),
            }
        }
    }
    assert!(
        bad.is_empty(),
        "{} failures:\n{}",
        bad.len(),
        bad.join("\n")
    );
}

/// One stored turn: what history keeps (our calls, never a dialect's text).
enum Turn {
    User(String),
    Model(Vec<Call>),
}

/// The context a model of `model` is sent: every turn rendered in its dialect.
fn context(model: &str, turns: &[Turn]) -> String {
    let d = for_model(model, None);
    turns
        .iter()
        .map(|t| match t {
            Turn::User(s) => format!("[user]{s}"),
            Turn::Model(calls) => format!(
                "[model]{}",
                crate::dialect::written::calls_in(d, calls).expect("renders")
            ),
        })
        .collect()
}

/// A model of `model` answers with `calls`: it writes them in its own dialect, the reply is
/// parsed, and history stores what came back.
fn answer(model: &str, calls: &[Call]) -> Turn {
    let d = for_model(model, None);
    let text = crate::dialect::written::calls_in(d, calls).expect("renders");
    let (_, got) = read_in(d, &text).expect("parses");
    assert_eq!(
        got,
        crate::dialect::written::calls_said(d.id, calls),
        "{model}: the reply parses to the calls it was written from"
    );
    Turn::Model(got)
}

/// THE CACHE: the model changes mid-chat (Claude → Qwen → Claude, and the other ways) while
/// turns keep being added. Back on a model, the context it was sent before is a byte-identical
/// prefix of the one it is sent now, so its provider's prompt cache still hits.
#[test]
fn a_model_switch_keeps_each_models_context_a_byte_identical_prefix() {
    let calls: Vec<Vec<Call>> = corpus().into_iter().map(|(_, c)| c).collect();
    for seq in [
        [
            "claude-sonnet-5-5",
            "qwen3.8-flash-next-iq3_s",
            "claude-sonnet-5-5",
        ],
        [
            "qwen3.8-flash-next-iq3_s",
            "claude-sonnet-5-5",
            "qwen3.8-flash-next-iq3_s",
        ],
        ["gemma-4-27b-it", "glm-4.7", "gemma-4-27b-it"],
        ["deepseek-v3.1", "claude-sonnet-5-5", "deepseek-v3.1"],
    ] {
        let mut turns: Vec<Turn> = vec![];
        let mut seen: Vec<(&str, String)> = vec![];
        for (step, model) in seq.iter().enumerate() {
            // this model's stretch: a few user turns and answers, each with calls
            for k in 0..3 {
                let i = (step * 3 + k) % calls.len();
                turns.push(Turn::User(format!("step {step} turn {k}")));
                turns.push(answer(model, &calls[i]));
                let now = context(model, &turns);
                for (m, before) in &seen {
                    if m == model {
                        assert!(
                            now.starts_with(before.as_str()),
                            "{seq:?}: {model}'s context changed under its cache at step {step}"
                        );
                    }
                }
                seen.push((model, now));
            }
        }
        // every model in the chat, rendered again now, still extends what it was sent
        for (m, before) in &seen {
            assert!(
                context(m, &turns).starts_with(before.as_str()),
                "{seq:?}: {m}"
            );
        }
    }
}

/// TIMING (run on demand: `--ignored --nocapture`): a 100-turn history, each turn prose and
/// a call, rendered for every native dialect three times (three passes). Prints the time
/// per dialect and in all; the number the render-cost work is measured by.
#[test]
#[ignore]
fn timing_history_render() {
    let calls: Vec<Vec<Call>> = corpus().into_iter().map(|(_, c)| c).collect();
    let history: String = (0..100)
        .map(|i| {
            format!(
                "step {i}\n{}\n",
                render_one(Grammar::shipped(), &calls[i % calls.len()][0])
            )
        })
        .collect();
    let all = std::time::Instant::now();
    for (id, _, src) in DIALECTS {
        if !matches!(src, Source::Crate { .. }) {
            continue;
        }
        let d = by_id(id);
        let t = std::time::Instant::now();
        std::hint::black_box(d.render_text(&history).expect("renders"));
        let first = t.elapsed();
        for _ in 0..2 {
            std::hint::black_box(d.render_text(&history).expect("renders"));
        }
        eprintln!(
            "TIMING {id:<14} {:>8.1} ms   (pass 1 {:>6.1} ms)",
            t.elapsed().as_secs_f64() * 1000.0,
            first.as_secs_f64() * 1000.0
        );
    }
    eprintln!(
        "TIMING all            {:>8.1} ms",
        all.elapsed().as_secs_f64() * 1000.0
    );
}

/// THE READER'S EDGES (PR #861 review): what is a call of ours and what is not.
#[test]
fn the_reader_takes_only_top_level_calls_outside_code() {
    let done = render_one(
        Grammar::shipped(),
        &Call {
            name: "stop".into(),
            arguments: json!({"reason": "why"}),
        },
    );
    let calls = |t: &str| crate::tool_parse::calls_of(Grammar::shipped(), t).len();
    assert_eq!(calls(&format!("ok {done}")), 1);
    assert_eq!(
        calls(&format!("[{done}]")),
        0,
        "nested in an array: not a call"
    );
    assert_eq!(
        calls(&format!("{{\"log\": {done}}}")),
        0,
        "nested in an object: not a call"
    );
    assert_eq!(
        calls(&format!("```\n{done}\n```")),
        0,
        "in a fence: a mention"
    );
    assert_eq!(
        calls(&format!("use `{done}` to end")),
        0,
        "in backticks: a mention"
    );
    assert_eq!(
        calls(&format!("<think>{done}</think>")),
        0,
        "in thinking: thinking"
    );
    assert_eq!(
        calls(&format!("{}{done}", gemma_markers().0)),
        0,
        "after an open native marker: wrapped"
    );
    assert_eq!(
        calls("{\"name\":\"Bob\",\"age\":3}"),
        0,
        "a record naming no tool: prose"
    );
    // a broken call quoted in backticks is a mention, not a malformed call
    let r = crate::model_format::read::read(
        "see `{\"name\": \"send\", \"arguments\": {oops}` here",
        crate::model_format::of(crate::model_format::DEFAULT),
    );
    assert_eq!(r.bad, None, "a quoted broken call is no fault");
}

/// A NATIVE call written inside code is shown, not run (the code mask is form-independent).
#[test]
fn a_native_call_inside_code_does_not_run() {
    let q = crate::model_format::of("qwen3");
    let block = written_call(NATIVE_ID, "stop", json!({"reason": "why"}));
    let fenced =
        crate::model_format::read::read(&format!("Like this:\n```\n{block}\n```\nthat is all."), q);
    assert!(
        crate::tool_parse::calls_of(Grammar::shipped(), &fenced.text).is_empty(),
        "{}",
        fenced.text
    );
    let real = crate::model_format::read::read(&format!("Done.\n{block}"), q);
    assert_eq!(
        crate::tool_parse::calls_of(Grammar::shipped(), &real.text).len(),
        1,
        "{}",
        real.text
    );
}

/// Every string argument (not only a `send`'s) round-trips through every native
/// dialect, markup and entities included.
#[test]
fn control_strings_with_markup_round_trip_everywhere() {
    let tricky = format!(
        "a &amp; b <x> {} \"q\" </think> & {}",
        Grammar::shipped().argument_close(),
        gemma_markers().0
    );
    let tricky = tricky.as_str();
    let cases = vec![
        Call {
            name: "stop".into(),
            arguments: json!({"reason": tricky}),
        },
        Call {
            name: "inquiry_answer".into(),
            arguments: json!({"answer": tricky}),
        },
        Call {
            name: "line_summary".into(),
            arguments: json!({"text": tricky}),
        },
    ];
    for (id, _, src) in DIALECTS {
        if matches!(src, Source::Default) {
            continue;
        }
        let d = by_id(id);
        for c in &cases {
            let text = crate::dialect::written::calls_in(d, std::slice::from_ref(c))
                .unwrap_or_else(|e| panic!("{id}: {e}"));
            let (_, got) = read_in(d, &text).unwrap_or_else(|e| panic!("{id}: {e}\n{text}"));
            assert_eq!(got, vec![c.clone()], "{id}\n{text}");
        }
    }
}

/// A render is a pure function of its calls: the same call set gives the same bytes
/// whatever was rendered before it (no memo of an earlier call set's shape).
#[test]
fn a_render_does_not_depend_on_what_was_rendered_before() {
    let all: Vec<Vec<Call>> = corpus().into_iter().map(|(_, c)| c).collect();
    for (id, _, src) in DIALECTS {
        if !matches!(src, Source::Crate { .. }) {
            continue;
        }
        let d = by_id(id);
        let forward: Vec<String> = all
            .iter()
            .map(|c| crate::dialect::written::calls_in(d, c).unwrap())
            .collect();
        let fresh = crate_dialect_for_test(id);
        let backward: Vec<String> = all
            .iter()
            .rev()
            .map(|c| crate::dialect::written::calls_in(&fresh, c).unwrap())
            .collect();
        let backward: Vec<String> = backward.into_iter().rev().collect();
        assert_eq!(forward, backward, "{id}");
    }
}

/// OUR OWN FORMS (#944): the chat's `call_form` picks `xml` for a model with no native
/// dialect; a native dialect wins over it; absent or anything else is `json`.
#[test]
fn a_call_form_picks_one_of_our_own_forms() {
    assert_eq!(for_model("claude-sonnet-5-5", Some("xml")).id, XML_ID);
    assert_eq!(for_model("some-unknown-model", Some("xml")).id, XML_ID);
    assert_eq!(for_model("claude-sonnet-5-5", None).id, DEFAULT_ID);
    assert_eq!(for_model("claude-sonnet-5-5", Some("json")).id, DEFAULT_ID);
    assert_eq!(for_model("claude-sonnet-5-5", Some("yaml")).id, DEFAULT_ID);
    assert_eq!(
        for_model("Qwen/Qwen3-8B", Some("xml")).id,
        "qwen3",
        "a native dialect wins"
    );
    assert_eq!(
        for_model("qwen2.5-vl-7b", Some("xml")).id,
        "qwen25",
        "a family's own form wins over `call_form`"
    );
}

/// OUR XML'S TEXT: every value an element of its own, a member of an object by its name, one
/// of a list an item, null an empty element; a text stands as it is but for the form's own
/// tags. Calls one per block, joined by a newline.
#[test]
fn xml_writes_every_value_as_an_element() {
    let d = by_id(XML_ID);
    let close = Grammar::shipped().argument_close();
    let calls = vec![
        Call {
            name: "send".into(),
            arguments: json!({
                "routing": {"target_id": "files"},
                "type": "read", "path": "a<b>.rs & \"c\"", "n": 7, "on": true,
                "none": null, "list": ["x", null, {"k": format!("a {close} b")}], "empty": [],
            }),
        },
        Call {
            name: "done".into(),
            arguments: json!({}),
        },
    ];
    let want = r#"<invoke name="send">
<parameter name="routing">
<parameter name="target_id">files</parameter>
</parameter>
<parameter name="type">read</parameter>
<parameter name="path">a<b>.rs & "c"</parameter>
<parameter name="n">7</parameter>
<parameter name="on">true</parameter>
<parameter name="none"/>
<parameter name="list">
<item>x</item>
<item/>
<item>
<parameter name="k">a &lt;/parameter> b</parameter>
</item>
</parameter>
<parameter name="empty"></parameter>
</invoke>
<invoke name="done">
</invoke>"#; // [markup]
    let text = crate::dialect::written::calls_in(d, &calls).unwrap();
    assert_eq!(text, want);
    let (prose, back) = read_in(d, &format!("Reading it.\n{text}")).unwrap();
    assert_eq!(prose, "Reading it.\n\n");
    assert_eq!(back, crate::dialect::written::calls_said(XML_ID, &calls));
}

/// A form whose arguments are texts holds a `send`'s verb and arguments in one JSON object
/// beside its routing, so a number stays a number; an argument that has the object's own name
/// is still the verb's. A call written with its verb beside the routing is read as it stands.
#[test]
fn a_form_of_texts_holds_a_sends_arguments_in_one_object() {
    let calls = vec![send_call(
        json!({"target_id": "timer"}),
        &json!({"type": "schedule", "n": 7, "payload": {"type": "send", "n": null}}),
    )];
    let held = r#"{"type":"schedule","n":7,"payload":{"type":"send","n":null}}"#;
    let mut of_texts = 0;
    for id in ids() {
        let d = by_id(id);
        let text = crate::dialect::written::calls_in(d, &calls).expect("written");
        let (_, back) = read_in(d, &text).unwrap_or_else(|e| panic!("{id}: {e}\n{text}"));
        assert_eq!(
            back,
            crate::dialect::written::calls_said(id, &calls),
            "{id}: {text}"
        );
        if d.holds != Holds::Texts {
            assert!(!text.contains(held), "{id}: {text}");
            continue;
        }
        of_texts += 1;
        assert_eq!(back, calls, "{id}: every type is kept");
        assert!(text.contains(held), "{id}: {text}");
        // the same call, its verb beside the routing
        let whole = written_call(
            id,
            "send",
            json!({"routing": {"target_id": "a"}, "type": "read", "path": "x.md"}),
        );
        let object = r#"{"type":"read","path":"x.md"}"#;
        // the held object cannot send the call elsewhere
        let astray = r#"{"type":"read","path":"x.md","routing":{"target_id":"b"}}"#;
        let (_, back) = read_in(d, &whole.replace(object, astray)).expect("read");
        assert_eq!(
            back[0].arguments["routing"],
            json!({"target_id": "a"}),
            "{id}"
        );
        let (head, tail) = whole.split_once(object).expect("the held object");
        // the verb's own arguments as this form writes each: a text, whatever stands in it
        let one = |name: &str, v: &str| {
            let at = head.rfind(super::native::held()).expect("its name");
            let open = head[..at].rfind('<').expect("its opener");
            let shut = tail.find('<').expect("its closer");
            let end = shut + tail[shut..].find('>').expect("the closer's end") + 1;
            format!(
                "{}{v}{}",
                head[open..].replace(super::native::held(), name),
                &tail[..end]
            )
        };
        let at = head[..head.rfind(super::native::held()).expect("its name")]
            .rfind('<')
            .expect("its opener");
        let shut = tail.find('<').expect("its closer");
        let end = shut + tail[shut..].find('>').expect("the closer's end") + 1;
        let flat = format!(
            "{}{}\n{}\n{}{}",
            &head[..at],
            one("type", "write"),
            one("path", "x.json"),
            one("bytes", r#"{"n": [1, 2]}"#),
            &tail[end..]
        );
        let (_, back) = read_in(d, &flat).unwrap_or_else(|e| panic!("{id}: {e}\n{flat}"));
        assert_eq!(
            back[0].arguments,
            json!({"routing": {"target_id": "a"}, "type": "write", "path": "x.json",
                   "bytes": r#"{"n": [1, 2]}"#}),
            "{id}: {flat}"
        );
    }
    assert!(of_texts > 3, "{of_texts}");
}

/// A JSON-bodied dialect writes `routing` as the object it is (no JSON text
/// in a string), markup inside a value escaped so it cannot close the block.
#[test]
fn a_json_bodied_dialect_writes_nested_arguments_as_objects() {
    let calls = vec![Call {
        name: "send".into(),
        arguments: json!({"routing": {"target_id": "notes"}, "type": "write", "path": "a.md", "bytes": format!("x {} y\n", closer(NATIVE_ID))}),
    }];
    for id in ["granite", "qwen3", "qwen25", "ergo"] {
        let d = by_id(id);
        let text =
            crate::dialect::written::calls_in(d, &calls).unwrap_or_else(|e| panic!("{id}: {e}"));
        assert!(
            text.contains(r#""routing": {"target_id": "notes"}"#)
                || text.contains(r#""routing":{"target_id":"notes"}"#),
            "{id}: {text}"
        );
        assert!(
            !text.contains(r#"\"target_id\""#),
            "{id}: nested JSON text in a string: {text}"
        );
        assert_eq!(
            text.matches(closer(NATIVE_ID).as_str()).count(),
            1,
            "{id}: {text}"
        );
        let (_, back) = read_in(d, &text).unwrap_or_else(|e| panic!("{id}: {e}\n{text}"));
        assert_eq!(back, calls, "{id}\n{text}");
    }
}

/// A call whose `arguments`, or the `routing` in them, a model writes as the JSON text of the
/// object is that call, in every form that holds them as JSON; a text that holds no object
/// is the fault it was.
#[test]
fn arguments_written_as_their_json_text_are_the_arguments() {
    let g = Grammar::shipped();
    let want = send_call(
        json!({"target_id": "notes"}),
        &json!({"type": "write", "path": "a.md", "bytes": "{\"n\":1}"}),
    );
    let (mut of_json, mut read) = (0, 0);
    for id in ids() {
        let d = by_id(id);
        let text =
            crate::dialect::written::calls_in(d, std::slice::from_ref(&want)).expect("written");
        // where the form writes the arguments as one JSON object
        let object = text.match_indices('{').map(|(i, _)| i).find_map(|i| {
            let mut de = serde_json::Deserializer::from_str(&text[i..]).into_iter::<Value>();
            let v = de.next()?.ok()?;
            (v == want.arguments).then(|| (i, i + de.byte_offset()))
        });
        let Some((at, end)) = object else { continue };
        of_json += 1;
        let with = |args: &Value| format!("{}{args}{}", &text[..at], &text[end..]);
        let routing = want.arguments["routing"].to_string();
        let mut inner = want.arguments.clone();
        inner["routing"] = json!(routing);
        for args in [
            json!(want.arguments.to_string()),
            inner.clone(),
            json!(inner.to_string()),
        ] {
            let text = with(&args);
            match read_in(d, &text) {
                Ok((_, back)) => {
                    assert_eq!(back, std::slice::from_ref(&want), "{id}: {text}");
                    read += 1;
                }
                // a parser that finds a call only by its object: the block is refused, and told
                Err(e) => assert!(args.is_string(), "{id}: {e}\n{text}"),
            }
        }
        let junk = with(&json!("[object Object]"));
        let read = read_in(d, &junk).map(|(_, calls)| calls);
        assert!(
            !read.is_ok_and(|calls| calls
                .iter()
                .any(|c| crate::tool_parse::from_call::tool_call(g, c).is_ok())),
            "{id}: {junk}"
        );
    }
    assert!(of_json > 4 && read > 2 * of_json, "{read} of {of_json}");
}

/// A string a model writes raw (no JSON text) is kept as its string.
#[test]
fn xml_keeps_a_raw_string_as_written() {
    let d = by_id(XML_ID);
    let (_, got) = read_in(d, &xml_block("stop", &[("reason", "the file is gone")])).unwrap();
    assert_eq!(
        got,
        vec![Call {
            name: "stop".into(),
            arguments: json!({"reason": "the file is gone"})
        }]
    );
}

/// A self-closing call (the opening line of the call, ending in `/>`) is that call with no arguments, next to a
/// full block; a `"/>` inside a later parameter does not close the call it sits in. No tool
/// takes no arguments, so the answer's read tells what the call lacks.
#[test]
fn xml_reads_a_self_closing_call_as_one_with_no_arguments() {
    let d = by_id(XML_ID);
    let self_closing = format!("{}/>", xml_open_of("stop").trim_end_matches('>'));
    let text = format!(
        "Waiting.\n{}\n{self_closing}",
        xml_block("stop", &[("reason", r#"a "/> b"#)])
    );
    let (prose, got) = read_in(d, &text).unwrap();
    assert_eq!(
        got,
        vec![
            Call {
                name: "stop".into(),
                arguments: json!({"reason": "a \"/> b"})
            },
            Call {
                name: "stop".into(),
                arguments: json!({})
            },
        ]
    );
    assert_eq!(prose, "Waiting.\n\n");
    let x = crate::model_format::of(XML_ID);
    let real = crate::model_format::read::read(&format!("Nothing more now.\n{self_closing}"), x);
    let bad = real.bad.expect("a stop with no reason is told");
    assert!(
        bad.contains(crate::model_format::texts::FAULT_STOP_REASON),
        "{bad}"
    );
}

/// A block that is no parameters is not read: the unread block is a fault, never a loss;
/// a block that never closes is cut.
#[test]
fn xml_faults_an_unread_or_cut_block() {
    let d = by_id(XML_ID);
    let unread = read_in(
        d,
        &format!(
            "{}\nrouting: files\n{}",
            xml_open_of("send"),
            Grammar::shipped().call_close()
        ),
    )
    .unwrap_err();
    assert!(unread.contains("`arguments`: `routing: files`"), "{unread}");
    let twice = read_in(
        d,
        &xml_block("stop", &[("reason", "\"a\""), ("reason", "\"b\"")]),
    )
    .unwrap_err();
    assert!(twice.contains("`reason`"), "{twice}");
    let cut = read_in(
        d,
        &format!(
            "{}\n{}files",
            xml_open_of("send"),
            xml_param_open("routing")
        ),
    )
    .unwrap_err();
    assert_eq!(cut, crate::model_format::texts::FAULT_CUT);
}

/// An XML call written inside code is shown, not run; one in the prose runs.
#[test]
fn an_xml_call_inside_code_does_not_run() {
    let x = crate::model_format::of(XML_ID);
    let block = written_call(XML_ID, "stop", json!({"reason": "why"}));
    let fenced =
        crate::model_format::read::read(&format!("Like this:\n```\n{block}\n```\nthat is all."), x);
    assert!(
        crate::tool_parse::calls_of(Grammar::shipped(), &fenced.text).is_empty(),
        "{}",
        fenced.text
    );
    let real = crate::model_format::read::read(&format!("Done.\n{block}"), x);
    assert_eq!(
        crate::tool_parse::calls_of(Grammar::shipped(), &real.text).len(),
        1,
        "{}",
        real.text
    );
    assert_eq!(real.bad, None);
}

/// A call of our JSON form in an xml answer is reported in the xml form, not run.
#[test]
fn a_json_call_in_an_xml_answer_is_reported_in_xml() {
    let x = crate::model_format::of(XML_ID);
    let r = crate::model_format::read::read(
        "Done.\n{\"name\":\"stop\",\"arguments\":{\"reason\":\"why\"}}",
        x,
    );
    assert!(
        crate::tool_parse::calls_of(Grammar::shipped(), &r.text).is_empty(),
        "{}",
        r.text
    );
    let bad = r.bad.expect("reported");
    assert!(bad.contains(&xml_open_of("stop")), "{bad}");
}

/// Texts and names that try every form's markup, entities and guesses.
fn hostile() -> Vec<String> {
    let mut out: Vec<String> = [
        "",
        " ",
        "\n",
        "\n\nx\n\n",
        "\r\nx\r\n",
        "\tx",
        "007",
        "1.0",
        "1e3",
        "+5",
        "True",
        "true",
        "None",
        "null",
        "&#110;ull",
        "&amp;#110;ull",
        "123456789012345678901234567890",
        "\"q\"",
        "\"",
        "'",
        "{",
        "{\"a\":1}",
        "[1, 2]",
        "{\"name\":\"send\",\"arguments\":{}}",
        "```json\n{}\n```",
        "`",
        "``` a",
        "<think>",
        "a </think> b",
        "&",
        "&lt;",
        "&amp;lt;",
        "&amp;amp;",
        "&#60;",
        "&quot;",
        "$x",
        "a:b",
        "a,b",
        "a;b",
        "item",
        "\u{2063}ARGS0.0\u{2063}",
        "Привіт ї",
        "日本",
        "🙂",
        "\\n \\u003c",
        "a\u{0}b",
        "\u{2028}",
    ]
    .map(String::from)
    .to_vec();
    // the markup every form writes around a call and a reply, whole and in its tags
    for id in ids() {
        let d = by_id(id);
        let call = written_call(
            id,
            "send",
            json!({"routing": {"target_id": "a"}, "k": ["v", null]}),
        );
        let reply = d
            .write(Say::Reply(&json!({"a": [null, "x"]})))
            .expect("a reply");
        for text in [call, reply] {
            out.extend(text.split_inclusive('>').map(str::to_string));
            out.push(text);
        }
    }
    out.sort();
    out.dedup();
    out
}

/// THERE AND BACK, EVERY FORM: hostile texts as values, as names and as the plain arguments
/// of a control tool, all in one call each, come back as the same calls but for the types
/// the form does not mark.
#[test]
fn every_dialect_carries_any_text() {
    let texts = hostile();
    let named: serde_json::Map<String, Value> = texts
        .iter()
        .enumerate()
        .map(|(i, t)| (t.clone(), json!(i)))
        .collect();
    let payload = json!({"type": "write", "texts": texts, "named": named,
        "n": [7, -1.5, true, false, null, {}, []], "deep": {"a": [{"b": [[null, "x"], {}]}]}});
    let mut calls = vec![send_call(json!({"target_id": "files"}), &payload)];
    calls.extend(texts.iter().map(|t| Call {
        name: "stop".into(),
        arguments: json!({"reason": t}),
    }));
    std::thread::scope(|s| {
        let runs: Vec<_> = ids()
            .into_iter()
            .map(|id| {
                let calls = &calls;
                s.spawn(move || {
                    let d = by_id(id);
                    let text = crate::dialect::written::calls_in(d, calls).expect("written");
                    let got = read_in(d, &text).map(|(_, c)| c);
                    let want = crate::dialect::written::calls_said(id, calls);
                    let got = got.unwrap_or_else(|e| panic!("{id}: {e}"));
                    assert_eq!(got.len(), want.len(), "{id}: calls read");
                    let bad: Vec<String> = got
                        .iter()
                        .zip(&want)
                        .flat_map(|(g, w)| differences("", &w.arguments, &g.arguments))
                        .take(12)
                        .collect();
                    assert!(bad.is_empty(), "{id}:\n{}", bad.join("\n"));
                })
            })
            .collect();
        let failed: Vec<String> = runs
            .into_iter()
            .filter_map(|r| r.join().err())
            .map(|e| e.downcast_ref::<String>().cloned().unwrap_or_default())
            .collect();
        assert!(failed.is_empty(), "{}", failed.join("\n"));
    });
}

/// Where `got` is not `want`, by path.
fn differences(path: &str, want: &Value, got: &Value) -> Vec<String> {
    match (want, got) {
        (Value::Object(w), Value::Object(g)) => w
            .iter()
            .flat_map(|(k, v)| match g.get(k) {
                Some(got) => differences(&format!("{path}.{k:?}"), v, got),
                None => vec![format!("{path}: no name {k:?}")],
            })
            .chain(
                g.keys()
                    .filter(|k| !w.contains_key(*k))
                    .map(|k| format!("{path}: name {k:?} from nowhere")),
            )
            .collect(),
        (Value::Array(w), Value::Array(g)) if w.len() == g.len() => w
            .iter()
            .zip(g)
            .enumerate()
            .flat_map(|(i, (w, g))| differences(&format!("{path}[{i}]"), w, g))
            .collect(),
        (w, g) if w == g => Vec::new(),
        (w, g) => vec![format!("{path}: want {w} got {g}")],
    }
}

/// WHAT A MODEL WROTE IS NOT GUESSED: numbers and words that are no text of the form, as a
/// model writes them, arrive as that text where the form marks no type.
#[test]
fn a_value_with_no_type_is_the_text_written() {
    for id in ids() {
        let d = by_id(id);
        for raw in [
            "007",
            "1.0",
            "1e3",
            "+5",
            "True",
            "123456789012345678901234567890",
        ] {
            // the value put where the form writes a number
            let at = written_call(
                id,
                "send",
                json!({"routing": {"target_id": "a"}, "n": 777_777}),
            );
            let text = at.replace("777777", raw);
            let got = d.read(&text);
            let n = got.iter().find_map(|p| match &p.what {
                What::Calls(c) => Some(c[0].arguments["n"].clone()),
                _ => None,
            });
            match d.holds {
                Holds::Notation | Holds::Elements => {
                    assert_eq!(n, Some(json!(raw)), "{id}: {text}")
                }
                // JSON marks a number; anything else there is told as broken
                _ => assert!(n.is_none_or(|n| n.is_number()), "{id}: {text}"),
            }
        }
    }
}

/// A REPLY IN EVERY FORM: the value stands in the form's own frame, whole; its own markup in
/// a text cannot end it. For `json` the bytes are the value's.
#[test]
fn every_dialect_writes_a_reply_in_its_frame() {
    let texts = hostile();
    let bare: Vec<_> = ids()
        .into_iter()
        .filter(|id| {
            let v = json!({"\u{1}": 1});
            by_id(id).write(Say::Reply(&v)).expect("writes") == v.to_string()
        })
        .collect();
    assert_eq!(
        bare,
        ["json", "ergo"],
        "only these show a reply as its JSON alone, under our header"
    );
    for id in ids() {
        let d = by_id(id);
        let write = |v: &Value| {
            d.write(Say::Reply(v))
                .unwrap_or_else(|e| panic!("{id}: {e}"))
        };
        let v = json!({"texts": texts, "n": 7, "none": null, "empty": []});
        let text = write(&v);
        let small = write(&json!({"\u{1}": 1}));
        match d.holds {
            Holds::Json if id == "json" => assert_eq!(text, v.to_string()),
            Holds::Json if bare.contains(&id) => {
                assert_eq!(
                    serde_json::from_str::<Value>(&text).expect("JSON"),
                    v,
                    "{id}"
                );
                // no text in it opens or ends a block of the form
                let parts = d.read(&text);
                assert!(
                    !parts.iter().any(|p| matches!(
                        p.what,
                        What::Calls(_) | What::Fault(..) | What::Open(..)
                    )),
                    "{id}: {parts:?}"
                );
            }
            Holds::Json | Holds::Texts => {
                let (open, close) = small
                    .split_once(&json!({"\u{1}": 1}).to_string())
                    .unwrap_or_else(|| panic!("{id}: {small}"));
                assert!(!open.is_empty(), "{id}: a frame");
                let body = text
                    .strip_prefix(open)
                    .and_then(|t| t.strip_suffix(close))
                    .expect("framed");
                assert_eq!(
                    serde_json::from_str::<Value>(body).expect("JSON"),
                    v,
                    "{id}"
                );
                for tag in [open.trim(), close.trim()]
                    .into_iter()
                    .filter(|t| t.contains('<'))
                {
                    assert!(!body.contains(tag), "{id}: {tag} in a text");
                }
            }
            Holds::Notation | Holds::Elements => {}
        }
        for v in [
            json!([]),
            json!({}),
            json!([1, "two"]),
            json!("a text"),
            Value::Null,
        ] {
            write(&v);
        }
        // a value it is asked for, and the answer read back
        let asked = json!({"expand": ["1", "2"], "why": "a <b> {c}"});
        let shown = d.value(&asked);
        let got = d
            .value_in(&format!("Here:\n{shown}\nDone."))
            .map(Value::Object);
        assert_eq!(got, Some(asked), "{id}: {shown}");
    }
}

/// What each form's template writes ahead of a call's opener (`Blocks::ahead`), pinned byte
/// for byte: the reader finds where a call starts by it, so one wrong byte loses the calls
/// of a whole model family. A form whose calls are not blocks has none.
const AHEAD: &[(&str, Option<&str>)] = &[
    ("json", None),
    ("xml", Some("")),
    ("qwen38", Some("")),
    ("qwen35", Some("")),
    ("qwen3coder", Some("")),
    ("qwen3", Some("")),
    ("qwen25", Some("")),
    ("deepseek_v31", Some("")),
    ("deepseek_v3", Some("")),
    ("glm47", Some("")),
    ("glm46", Some("")),
    ("glm45", Some("")),
    ("kimi_k2", Some("")),
    ("minimax_m3", Some("")),
    ("minimax_m2", Some("")),
    ("gemma4", Some("")),
    ("inkling", Some("<|message_model|>")),
    ("granite", Some("")),
    ("ergo", Some("")),
];

#[test]
fn what_stands_ahead_of_a_call_is_pinned_for_every_form() {
    let got: Vec<(&str, Option<String>)> = ids()
        .into_iter()
        .map(|id| (id, by_id(id).blocks().map(|b| b.ahead.clone())))
        .collect();
    let want: Vec<(&str, Option<String>)> = AHEAD
        .iter()
        .map(|(id, a)| (*id, a.map(str::to_string)))
        .collect();
    assert_eq!(got, want, "{got:#?}");
}
