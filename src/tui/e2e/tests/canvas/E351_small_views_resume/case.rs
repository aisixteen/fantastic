//! E351 small_views_resume (#1251): the credential store's view and an MCP connector's view
//! each show what changed while the page could not hear of it. A case of E155's
//! Renderers group (#925), on the model of E306.
//!
//! Why whole product: the page's socket, the kernel's events and a peer's or a server's answers meet a view's own re-read only in a real page over a real host.
//!
//! The two cells are seeded at the group's launch ([`seeds`]): a credential store, and an MCP
//! connector that reads its key there, which the page's `create` cannot give it. For each cell
//! [`resume::resumes`] plays four changes made from outside the page, each one more than the view
//! showed before: live; r1 while the page's socket is down; r2 while the page is deaf to events;
//! r3 while the cell is closed.
//!
//! A change is, for the store, a value `set` on a declared ref: its field NAMES come to the view,
//! and check 4 reads that no value ever did. For the connector it is a tool the fake server
//! (`mocks::mcp`, E95's) lists from now on and the agent's own `boot`, which lists again.

use fantastic_e2e::browser::ordered_checks::{page_errors, Checks};
use fantastic_e2e::browser::reset;
use fantastic_e2e::browser::resume;
use fantastic_e2e::browser::rig::Rig;
use fantastic_e2e::cdp::Page;
use fantastic_e2e::mocks::mcp::Fake;
use fantastic_e2e::ui::Ui;
use fantastic_e2e::Result;
use serde_json::{json, Map, Value};

const CANVAS: &str = "canvas_root";
/// The credential store, and the connector whose key it holds.
pub const CREDS: &str = "e351_creds";
pub const MCP: &str = "e351_mcp";
/// The ref of the connector's key, and the key: made up, as every value here.
const KEY_REF: &str = "e351/server";
const KEY: &str = "e351-made-up-server-key";

/// The ref change `n` stores a value of, the field name it brings, and the value the view never shows.
fn made_ref(n: usize) -> String {
    format!("e351/ref-{n}")
}
fn field(n: usize) -> String {
    format!("e351_field_{n}")
}
fn value(n: usize) -> String {
    format!("e351-made-up-value-{n}")
}

/// The tool the server lists from change `n` on.
fn tool(n: usize) -> String {
    format!("e351_tool_{n}")
}

/// The fake MCP server: it lists no tool until a change offers one.
///
/// # Errors
/// Its port cannot be bound.
pub async fn server() -> Result<Fake> {
    Fake::serving(KEY, Vec::new()).await
}

/// The two cells: the store with every ref declared (a value is `set` in the case), and the
/// connector with its line on the store, side by side.
pub fn seeds(server: &Fake) -> Vec<Value> {
    let mut refs = Map::new();
    refs.insert(
        KEY_REF.into(),
        json!({"host": format!("127.0.0.1:{}", server.server.port)}),
    );
    for n in 1..=4 {
        refs.insert(made_ref(n), json!({"host": "e351.invalid"}));
    }
    vec![
        json!({"id": CREDS, "handler_module": "credential_store.tools", "refs": refs, "x": 40, "y": 40, "w": 520, "h": 420}),
        json!({"id": MCP, "handler_module": "mcp_client.tools", "url": server.url(),
               "credentials": {"store": CREDS, "ref": KEY_REF}, "can": {CREDS: {"call": ["get"]}},
               "x": 600, "y": 40, "w": 520, "h": 420}),
    ]
}

/// A call to a cell from outside the page; a refusal is an error.
async fn told(rig: &Rig, id: &str, payload: Value) -> Result<Value> {
    let got = rig.cell_call(id, payload).await?;
    match got.get("error") {
        Some(e) => Err(format!("{id}: {e}").into()),
        None => Ok(got),
    }
}

/// `set` the value of ref `name`: one field.
async fn set(rig: &Rig, name: &str, field: &str, value: &str) -> Result<()> {
    let mut fields = Map::new();
    fields.insert(field.to_string(), json!(value));
    told(
        rig,
        CREDS,
        json!({"type": "set", "ref": name, "fields": fields}),
    )
    .await
    .map(|_| ())
}

/// Whether cell `id`'s view shows `text`.
async fn shows(pg: &Page, id: &str, text: &str) -> Result<bool> {
    Ok(Ui::new(pg)
        .cell(id)
        .text()
        .await?
        .is_some_and(|t| t.contains(text)))
}

async fn body(
    rig: &Rig,
    server: &Fake,
    pg: &Page,
    r: &mut Checks,
    info: &mut Map<String, Value>,
) -> Result<()> {
    let drawn = pg
        .until_fn(40.0, || async {
            Ok(shows(pg, CREDS, &made_ref(1)).await? && shows(pg, MCP, "TOOLS · 0").await?)
        })
        .await?;
    r.set(
        "E351: 0 the store's refs and the connector with no tool are drawn",
        drawn,
    );
    // the store: a value set on a declared ref brings the name of its field
    let found = resume::resumes(
        rig,
        pg,
        CANVAS,
        CREDS,
        |n| async move { set(rig, &made_ref(n), &field(n), &value(n)).await },
        |n| async move { shows(pg, CREDS, &field(n)).await },
    )
    .await?;
    for (name, ok) in found.named("E351: credentials r", "the credential store's view") {
        r.set(&name, ok);
    }
    // names only: the view holds all four fields, and in its text or its markup no value
    let view = Ui::new(pg).cell(CREDS);
    let text = view.text().await?.unwrap_or_default();
    let markup = view.html().await?.unwrap_or_default();
    let shown_values: Vec<usize> = (1..=4)
        .filter(|n| text.contains(&value(*n)) || markup.contains(&value(*n)))
        .collect();
    info.insert("credentials_view".into(), json!(text));
    r.set(
        "E351: credentials 4 the view names every field and shows no value",
        (1..=4).all(|n| text.contains(&field(n)))
            && shown_values.is_empty()
            && !markup.contains(KEY),
    );
    // the connector: a tool the server lists from now on, listed again by the agent's `boot`
    let found = resume::resumes(
        rig,
        pg,
        CANVAS,
        MCP,
        |n| async move {
            server.offer(json!({"name": tool(n), "inputSchema": {"type": "object"}}));
            told(rig, MCP, json!({"type": "boot"})).await.map(|_| ())
        },
        |n| async move { shows(pg, MCP, &tool(n)).await },
    )
    .await?;
    for (name, ok) in found.named("E351: mcp r", "the MCP connector's view") {
        r.set(&name, ok);
    }
    let errs = page_errors(&pg.logs());
    r.set("E351: 5 no page error", errs.is_empty());
    info.insert("page_errors".into(), json!(errs));
    Ok(())
}

/// The case: the connector's key set and its (empty) tool list read, then the page at
/// 1700 x 1000, closed with its storage cleared ([`reset::clear_page`]).
pub async fn case(
    rig: &mut Rig,
    server: &Fake,
    r: &mut Checks,
    info: &mut Map<String, Value>,
) -> Result<()> {
    set(rig, KEY_REF, "api_key", KEY).await?;
    told(rig, MCP, json!({"type": "boot"})).await?;
    let rp = rig.page(1700, 1000, &[]).await?;
    let res = body(rig, server, &rp, r, info).await;
    reset::clear_page(rig, rp).await?;
    res
}
