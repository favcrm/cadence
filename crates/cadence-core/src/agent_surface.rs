//! CAD-2970: A2UI Beyond Form (`cadence/chat-v2`) compiler & validator.
//!
//! Extends the Pilot v1 form gate (`crate::agent_form`, `BASIC_CATALOG`) with
//! four compiled surface archetypes under `CHAT_V2_CATALOG`:
//! - `metrics`: `MetricStrip` + optional `MiniChart` (inline data only)
//! - `breakdown`: `Breakdown` + zero-authority submit `Button`
//! - `table`: `DataTable` (inline rows, column schema, optional filter & disclosure)
//! - `compare`: `OptionCompare` (2-4 structured option cards)
//!
//! All specs compile into deterministic A2UI v1.0 `createSurface` envelopes
//! and pass through [`check`] before returning. No external URLs, no HTML/JS,
//! no `functionCall` actions, no `obscured` fields, and no reserved proof keys.

use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use crate::agent_form::{
    self, bad, binding, body, boolean, fields, ident, ident_ok, kind, object, refuse, required,
    spec_text, text, unreserved, Form, ALIGN, BASIC_CATALOG, JUSTIFY, MAX_BYTES, MAX_COMPONENTS,
    MAX_CONTEXT, MAX_DATA_BYTES, MAX_DEPTH, MAX_FALLBACK, MAX_ID, MAX_LABEL, MAX_TEXT,
};
use crate::error::Result;

/// The v2 chat surface catalog owned by Cadence.
pub const CHAT_V2_CATALOG: &str = "https://cadencecloud.app/catalogs/chat/v2.json";

const TONES: &[&str] = &["ok", "warn", "fail", "info", "accent", "muted"];
const COLUMN_KINDS: &[&str] = &["text", "number", "status", "issue"];
const URL_KEYS: &[&str] = &["url", "uri", "href", "src"];

const MAX_KPIS: usize = 8;
const MAX_WINDOWS: usize = 4;
const MAX_SERIES: usize = 24;
const MAX_BREAKDOWN: usize = 6;
const MAX_COLUMNS: usize = 6;
const MAX_ROWS: usize = 20;
const MAX_COMPARE_OPTIONS: usize = 4;
const MAX_DETAILS: usize = 6;

/// Compile a flat spec (`form`, `metrics`, `breakdown`, `table`, `compare`) into
/// an A2UI v1.0 envelope and run it through [`check`].
/// If `"kind"` is absent or `"form"`, compiles via `agent_form::compile`.
pub fn compile(spec: &Value) -> Result<Form> {
    let top = spec
        .as_object()
        .ok_or_else(|| refuse("/", "must be an object"))?;
    match top.get("kind") {
        None => agent_form::compile(spec),
        Some(k) => {
            let kind_str = k.as_str().unwrap_or_default();
            match kind_str {
                "form" => {
                    let mut stripped = top.clone();
                    stripped.remove("kind");
                    agent_form::compile(&Value::Object(stripped))
                }
                "metrics" => compile_metrics(top),
                "breakdown" => compile_breakdown(top),
                "table" => compile_table(top),
                "compare" => compile_compare(top),
                _ => Err(refuse(
                    "/kind",
                    "must be one of form, metrics, breakdown, table, compare",
                )),
            }
        }
    }
}

/// Check one A2UI `createSurface` envelope against either `BASIC_CATALOG`
/// (`agent_form::check`) or `CHAT_V2_CATALOG`.
pub fn check(envelope: &Value) -> Result<Form> {
    let bytes = serde_json::to_vec(envelope).map_err(|e| bad("/", e))?;
    if bytes.len() > MAX_BYTES {
        return Err(bad("/", format!("is over {MAX_BYTES} bytes")));
    }
    let top = object(envelope, "")?;
    fields(top, "", &["version", "createSurface"])?;
    if top.get("version").and_then(Value::as_str) != Some("1.0") {
        return Err(bad("/version", "must be \"1.0\""));
    }
    let p = "/createSurface";
    let create = object(required(top, "", "createSurface")?, p)?;
    let catalog = required(create, p, "catalogId")?
        .as_str()
        .unwrap_or_default();
    if catalog == BASIC_CATALOG {
        return agent_form::check(envelope);
    }
    if catalog != CHAT_V2_CATALOG {
        return Err(bad(
            "/createSurface/catalogId",
            format!("must be {BASIC_CATALOG} or {CHAT_V2_CATALOG}"),
        ));
    }
    fields(
        create,
        p,
        &[
            "surfaceId",
            "catalogId",
            "components",
            "dataModel",
            "sendDataModel",
        ],
    )?;
    ident(
        required(create, p, "surfaceId")?,
        "/createSurface/surfaceId",
    )?;
    if let Some(v) = create.get("sendDataModel") {
        boolean(v, "/createSurface/sendDataModel")?;
    }
    let data_model = create.get("dataModel");
    if let Some(data) = data_model {
        object(data, "/createSurface/dataModel")?;
        unreserved(data, "/createSurface/dataModel", 0)?;
        safe_data_tree(data, "/createSurface/dataModel", 0)?;
        if serde_json::to_vec(data).map_or(usize::MAX, |b| b.len()) > MAX_DATA_BYTES {
            return Err(bad(
                "/createSurface/dataModel",
                format!("is over {MAX_DATA_BYTES} bytes"),
            ));
        }
    }

    let cp = "/createSurface/components";
    let list = required(create, "/createSurface", "components")?
        .as_array()
        .ok_or_else(|| bad(cp, "must be an array"))?;
    if list.is_empty() || list.len() > MAX_COMPONENTS {
        return Err(bad(cp, format!("takes 1-{MAX_COMPONENTS} components")));
    }
    let mut by_id: Vec<(&str, &Map<String, Value>)> = Vec::with_capacity(list.len());
    for (i, c) in list.iter().enumerate() {
        let path = format!("{cp}/{i}");
        let obj = v2_component(c, &path, data_model)?;
        let id = obj["id"].as_str().unwrap_or_default();
        if by_id.iter().any(|(seen, _)| *seen == id) {
            return Err(bad(&path, format!("id '{id}' is used twice")));
        }
        by_id.push((id, obj));
    }
    let order = v2_tree(&by_id)?;
    v2_answers_what_it_shows(&by_id)?;
    if by_id.iter().filter(|(_, c)| kind(c) == "Card").count() > 1 {
        return Err(bad(cp, "takes at most one Card"));
    }

    Ok(Form {
        envelope: envelope.clone(),
        fallback: v2_fallback(&order, data_model),
        digest: format!("{:x}", Sha256::digest(&bytes)),
    })
}

// ---------------------------------------------------------------------------
// Compilers for the 4 beyond-form specs
// ---------------------------------------------------------------------------

fn surface_id(top: &Map<String, Value>, default_id: &str) -> Result<Value> {
    match top.get("id") {
        Some(id) if ident_ok(id) => Ok(id.clone()),
        Some(_) => Err(refuse("/id", "must be an id of 1-64 [A-Za-z0-9_-]")),
        None => Ok(Value::from(default_id)),
    }
}

fn reject_unknown(top: &Map<String, Value>, allowed: &[&str]) -> Result<()> {
    if let Some(k) = top.keys().find(|k| !allowed.contains(&k.as_str())) {
        return Err(refuse(&format!("/{k}"), "is not accepted"));
    }
    Ok(())
}

fn compile_metrics(top: &Map<String, Value>) -> Result<Form> {
    reject_unknown(
        top,
        &[
            "kind",
            "id",
            "title",
            "subtitle",
            "window",
            "kpis",
            "windows",
            "series",
            "seriesLabel",
            "secondaryLabel",
        ],
    )?;
    let id = surface_id(top, "metrics")?;
    let title = top.get("title");
    if let Some(t) = title {
        spec_text(t, "/title", MAX_LABEL, false)?;
    }
    let subtitle = top.get("subtitle");
    if let Some(t) = subtitle {
        spec_text(t, "/subtitle", MAX_LABEL, false)?;
    }
    let window = top.get("window");
    if let Some(w) = window {
        spec_text(w, "/window", MAX_ID, false)?;
    }
    let kpis = top
        .get("kpis")
        .ok_or_else(|| refuse("/kpis", "is required"))?;
    let kpi_list = kpis
        .as_array()
        .ok_or_else(|| refuse("/kpis", "must be a list"))?;
    if kpi_list.is_empty() || kpi_list.len() > MAX_KPIS {
        return Err(refuse("/kpis", format!("takes 1-{MAX_KPIS} entries")));
    }

    let mut data = Map::new();
    data.insert("kpis".into(), kpis.clone());
    if let Some(s) = top.get("series") {
        let arr = s
            .as_array()
            .ok_or_else(|| refuse("/series", "must be a list"))?;
        if arr.is_empty() || arr.len() > MAX_SERIES {
            return Err(refuse("/series", format!("takes 1-{MAX_SERIES} entries")));
        }
        data.insert("series".into(), s.clone());
    }
    if let Some(w) = top.get("windows") {
        let arr = w
            .as_array()
            .ok_or_else(|| refuse("/windows", "must be a list"))?;
        if arr.is_empty() || arr.len() > MAX_WINDOWS {
            return Err(refuse("/windows", format!("takes 1-{MAX_WINDOWS} entries")));
        }
        data.insert("windows".into(), w.clone());
    }

    let mut children: Vec<Value> = Vec::new();
    let mut components: Vec<Value> = vec![
        json!({"id": "root", "component": "Card", "child": "body"}),
        Value::Null,
    ];
    if let Some(t) = title {
        children.push("title".into());
        components.push(json!({"id": "title", "component": "Text", "text": t}));
    }
    if let Some(s) = subtitle {
        children.push("subtitle".into());
        components
            .push(json!({"id": "subtitle", "component": "Text", "variant": "caption", "text": s}));
    }
    let mut strip = Map::new();
    strip.insert("id".into(), "strip".into());
    strip.insert("component".into(), "MetricStrip".into());
    strip.insert("items".into(), json!({"@path": "/kpis"}));
    if let Some(w) = window {
        strip.insert("window".into(), w.clone());
    }
    if data.contains_key("windows") {
        strip.insert("windows".into(), json!({"@path": "/windows"}));
    }
    children.push("strip".into());
    components.push(Value::Object(strip));

    if data.contains_key("series") {
        let mut chart = Map::new();
        chart.insert("id".into(), "chart".into());
        chart.insert("component".into(), "MiniChart".into());
        chart.insert("data".into(), json!({"@path": "/series"}));
        if let Some(sl) = top.get("seriesLabel") {
            spec_text(sl, "/seriesLabel", MAX_LABEL, false)?;
            chart.insert("seriesLabel".into(), sl.clone());
        }
        if let Some(sl2) = top.get("secondaryLabel") {
            spec_text(sl2, "/secondaryLabel", MAX_LABEL, false)?;
            chart.insert("secondaryLabel".into(), sl2.clone());
        }
        children.push("chart".into());
        components.push(Value::Object(chart));
    }

    components[1] = json!({"id": "body", "component": "Column", "children": children});
    check(&json!({
        "version": "1.0",
        "createSurface": {
            "surfaceId": id,
            "catalogId": CHAT_V2_CATALOG,
            "dataModel": data,
            "components": components,
        }
    }))
}

fn compile_breakdown(top: &Map<String, Value>) -> Result<Form> {
    reject_unknown(
        top,
        &[
            "kind",
            "id",
            "title",
            "intro",
            "currency",
            "unit",
            "target",
            "totalLabel",
            "submit",
            "items",
        ],
    )?;
    let id = surface_id(top, "breakdown")?;
    let title = top.get("title");
    if let Some(t) = title {
        spec_text(t, "/title", MAX_LABEL, false)?;
    }
    let intro = top.get("intro");
    if let Some(t) = intro {
        spec_text(t, "/intro", MAX_TEXT, true)?;
    }
    let submit = match top.get("submit") {
        Some(t) => {
            spec_text(t, "/submit", 60, false)?;
            t.clone()
        }
        None => Value::from("Send allocation"),
    };
    let items = top
        .get("items")
        .ok_or_else(|| refuse("/items", "is required"))?;
    let item_arr = items
        .as_array()
        .ok_or_else(|| refuse("/items", "must be a list"))?;
    if item_arr.len() < 2 || item_arr.len() > MAX_BREAKDOWN {
        return Err(refuse("/items", format!("takes 2-{MAX_BREAKDOWN} entries")));
    }

    let mut data = Map::new();
    data.insert("items".into(), items.clone());

    let mut children: Vec<Value> = Vec::new();
    let mut components: Vec<Value> = vec![
        json!({"id": "root", "component": "Card", "child": "body"}),
        Value::Null,
    ];
    if let Some(t) = title {
        children.push("title".into());
        components.push(json!({"id": "title", "component": "Text", "text": t}));
    }
    if let Some(t) = intro {
        children.push("intro".into());
        components.push(json!({"id": "intro", "component": "Text", "variant": "body", "text": t}));
    }
    let mut bk = Map::new();
    bk.insert("id".into(), "breakdown".into());
    bk.insert("component".into(), "Breakdown".into());
    bk.insert("items".into(), json!({"@path": "/items"}));
    for opt_str in ["currency", "unit", "totalLabel"] {
        if let Some(v) = top.get(opt_str) {
            spec_text(v, &format!("/{opt_str}"), MAX_LABEL, false)?;
            bk.insert(opt_str.into(), v.clone());
        }
    }
    if let Some(t) = top.get("target") {
        if !t.as_f64().is_some_and(|n| n.is_finite() && n >= 0.0) {
            return Err(refuse("/target", "must be a non-negative finite number"));
        }
        bk.insert("target".into(), t.clone());
    }
    children.push("breakdown".into());
    components.push(Value::Object(bk));

    children.push("submit".into());
    components.push(json!({
        "id": "submit",
        "component": "Button",
        "variant": "primary",
        "child": "submit_label",
        "action": {
            "event": {
                "name": "answer",
                "context": { "items": { "@path": "/items" } }
            }
        }
    }));
    components.push(json!({"id": "submit_label", "component": "Text", "text": submit}));
    components[1] = json!({"id": "body", "component": "Column", "children": children});

    check(&json!({
        "version": "1.0",
        "createSurface": {
            "surfaceId": id,
            "catalogId": CHAT_V2_CATALOG,
            "dataModel": data,
            "components": components,
        }
    }))
}

fn compile_table(top: &Map<String, Value>) -> Result<Form> {
    reject_unknown(
        top,
        &[
            "kind",
            "id",
            "title",
            "totalCount",
            "columns",
            "rows",
            "filterColumn",
            "disclosureKey",
        ],
    )?;
    let id = surface_id(top, "table")?;
    let title = top.get("title");
    if let Some(t) = title {
        spec_text(t, "/title", MAX_LABEL, false)?;
    }
    let columns = top
        .get("columns")
        .ok_or_else(|| refuse("/columns", "is required"))?;
    let col_arr = columns
        .as_array()
        .ok_or_else(|| refuse("/columns", "must be a list"))?;
    if col_arr.is_empty() || col_arr.len() > MAX_COLUMNS {
        return Err(refuse("/columns", format!("takes 1-{MAX_COLUMNS} entries")));
    }
    let rows = top
        .get("rows")
        .ok_or_else(|| refuse("/rows", "is required"))?;
    let row_arr = rows
        .as_array()
        .ok_or_else(|| refuse("/rows", "must be a list"))?;
    if row_arr.len() > MAX_ROWS {
        return Err(refuse("/rows", format!("takes at most {MAX_ROWS} entries")));
    }

    let mut data = Map::new();
    data.insert("rows".into(), rows.clone());

    let mut children: Vec<Value> = Vec::new();
    let mut components: Vec<Value> = vec![
        json!({"id": "root", "component": "Card", "child": "body"}),
        Value::Null,
    ];
    if let Some(t) = title {
        children.push("title".into());
        components.push(json!({"id": "title", "component": "Text", "text": t}));
    }
    let mut tbl = Map::new();
    tbl.insert("id".into(), "table".into());
    tbl.insert("component".into(), "DataTable".into());
    tbl.insert("columns".into(), columns.clone());
    tbl.insert("rows".into(), json!({"@path": "/rows"}));
    if let Some(tc) = top.get("totalCount") {
        if !tc.is_u64() {
            return Err(refuse("/totalCount", "must be a non-negative integer"));
        }
        tbl.insert("totalCount".into(), tc.clone());
    }
    if let Some(fc) = top.get("filterColumn") {
        spec_text(fc, "/filterColumn", MAX_ID, false)?;
        tbl.insert("filterColumn".into(), fc.clone());
    }
    if let Some(dk) = top.get("disclosureKey") {
        spec_text(dk, "/disclosureKey", MAX_ID, false)?;
        tbl.insert("disclosureKey".into(), dk.clone());
    }
    children.push("table".into());
    components.push(Value::Object(tbl));
    components[1] = json!({"id": "body", "component": "Column", "children": children});

    check(&json!({
        "version": "1.0",
        "createSurface": {
            "surfaceId": id,
            "catalogId": CHAT_V2_CATALOG,
            "dataModel": data,
            "components": components,
        }
    }))
}

fn compile_compare(top: &Map<String, Value>) -> Result<Form> {
    reject_unknown(top, &["kind", "id", "title", "options"])?;
    let id = surface_id(top, "compare")?;
    let title = top.get("title");
    if let Some(t) = title {
        spec_text(t, "/title", MAX_LABEL, false)?;
    }
    let options = top
        .get("options")
        .ok_or_else(|| refuse("/options", "is required"))?;
    let opt_arr = options
        .as_array()
        .ok_or_else(|| refuse("/options", "must be a list"))?;
    if opt_arr.len() < 2 || opt_arr.len() > MAX_COMPARE_OPTIONS {
        return Err(refuse(
            "/options",
            format!("takes 2-{MAX_COMPARE_OPTIONS} entries"),
        ));
    }

    let mut data = Map::new();
    data.insert("options".into(), options.clone());

    let mut children: Vec<Value> = Vec::new();
    let mut components: Vec<Value> = vec![
        json!({"id": "root", "component": "Card", "child": "body"}),
        Value::Null,
    ];
    if let Some(t) = title {
        children.push("title".into());
        components.push(json!({"id": "title", "component": "Text", "text": t}));
    }
    children.push("compare".into());
    components.push(json!({
        "id": "compare",
        "component": "OptionCompare",
        "options": { "@path": "/options" }
    }));
    components[1] = json!({"id": "body", "component": "Column", "children": children});

    check(&json!({
        "version": "1.0",
        "createSurface": {
            "surfaceId": id,
            "catalogId": CHAT_V2_CATALOG,
            "dataModel": data,
            "components": components,
        }
    }))
}

// ---------------------------------------------------------------------------
// Strict CHAT_V2_CATALOG Envelope Validator
// ---------------------------------------------------------------------------

fn safe_data_tree(v: &Value, path: &str, depth: usize) -> Result<()> {
    if depth > 16 {
        return Err(bad(path, "is nested too deeply"));
    }
    match v {
        Value::Object(map) => map.iter().try_for_each(|(k, x)| {
            let at = format!("{path}/{k}");
            if URL_KEYS.contains(&k.as_str()) {
                return Err(bad(&at, "URL fields are not accepted in surface data"));
            }
            safe_data_tree(x, &at, depth + 1)
        }),
        Value::Array(items) => items
            .iter()
            .enumerate()
            .try_for_each(|(i, x)| safe_data_tree(x, &format!("{path}/{i}"), depth + 1)),
        Value::String(_) => body(v, path, MAX_TEXT),
        Value::Number(n) => {
            if n.as_f64().is_some_and(f64::is_finite) {
                Ok(())
            } else {
                Err(bad(path, "must be a finite number"))
            }
        }
        Value::Bool(_) | Value::Null => Ok(()),
    }
}

fn resolve_data<'a>(v: &'a Value, data: Option<&'a Value>, path: &str) -> Result<&'a Value> {
    if let Some(ptr) = v.as_object().and_then(|o| o.get("@path")) {
        binding(v, path)?;
        let ptr_s = ptr.as_str().unwrap_or_default();
        return data
            .and_then(|d| d.pointer(ptr_s))
            .ok_or_else(|| bad(path, format!("binding '{ptr_s}' has no data in dataModel")));
    }
    Ok(v)
}

fn one_of(v: &Value, path: &str, allowed: &[&str]) -> Result<()> {
    match v.as_str() {
        Some(s) if allowed.contains(&s) => Ok(()),
        _ => Err(bad(path, format!("must be one of {}", allowed.join(", ")))),
    }
}

fn v2_component<'a>(
    v: &'a Value,
    path: &str,
    data: Option<&'a Value>,
) -> Result<&'a Map<String, Value>> {
    let obj = object(v, path)?;
    ident(required(obj, path, "id")?, &format!("{path}/id"))?;
    let name = required(obj, path, "component")?
        .as_str()
        .unwrap_or_default();

    let allowed: &[&str] = match name {
        "Card" => &["id", "component", "weight", "child"],
        "Column" | "Row" => &["id", "component", "weight", "children", "align", "justify"],
        "Text" => &["id", "component", "weight", "text", "variant"],
        "Divider" => &["id", "component", "weight", "axis"],
        "Button" => &["id", "component", "weight", "child", "variant", "action"],
        "MetricStrip" => &["id", "component", "weight", "items", "window", "windows"],
        "MiniChart" => &[
            "id",
            "component",
            "weight",
            "data",
            "seriesLabel",
            "secondaryLabel",
        ],
        "Breakdown" => &[
            "id",
            "component",
            "weight",
            "items",
            "currency",
            "unit",
            "target",
            "totalLabel",
        ],
        "DataTable" => &[
            "id",
            "component",
            "weight",
            "columns",
            "rows",
            "totalCount",
            "filterColumn",
            "disclosureKey",
        ],
        "OptionCompare" => &["id", "component", "weight", "options"],
        _ => {
            return Err(bad(
                &format!("{path}/component"),
                format!("'{name}' is not in the cadence/chat-v2 catalog"),
            ));
        }
    };
    fields(obj, path, allowed)?;
    if obj.get("weight").is_some_and(|w| !w.is_number()) {
        return Err(bad(&format!("{path}/weight"), "must be a number"));
    }

    match name {
        "Card" => ident(required(obj, path, "child")?, &format!("{path}/child"))?,
        "Column" | "Row" => {
            let list = required(obj, path, "children")?
                .as_array()
                .ok_or_else(|| bad(&format!("{path}/children"), "must be a list"))?;
            if list.is_empty() || list.len() > MAX_COMPONENTS {
                return Err(bad(
                    &format!("{path}/children"),
                    format!("takes 1-{MAX_COMPONENTS} entries"),
                ));
            }
            for (i, cid) in list.iter().enumerate() {
                ident(cid, &format!("{path}/children/{i}"))?;
            }
            if let Some(a) = obj.get("align") {
                one_of(a, &format!("{path}/align"), ALIGN)?;
            }
            if let Some(j) = obj.get("justify") {
                one_of(j, &format!("{path}/justify"), JUSTIFY)?;
            }
        }
        "Text" => {
            let tv = required(obj, path, "text")?;
            if tv.is_object() {
                binding(tv, &format!("{path}/text"))?;
            } else {
                body(tv, &format!("{path}/text"), MAX_TEXT)?;
            }
            if let Some(var) = obj.get("variant") {
                one_of(var, &format!("{path}/variant"), &["caption", "body"])?;
            }
        }
        "Divider" => {
            if let Some(ax) = obj.get("axis") {
                one_of(ax, &format!("{path}/axis"), &["horizontal"])?;
            }
        }
        "Button" => {
            ident(required(obj, path, "child")?, &format!("{path}/child"))?;
            if let Some(var) = obj.get("variant") {
                one_of(
                    var,
                    &format!("{path}/variant"),
                    &["default", "primary", "borderless"],
                )?;
            }
            v2_action(required(obj, path, "action")?, &format!("{path}/action"))?;
        }
        "MetricStrip" => check_metric_strip(obj, path, data)?,
        "MiniChart" => check_mini_chart(obj, path, data)?,
        "Breakdown" => check_breakdown(obj, path, data)?,
        "DataTable" => check_data_table(obj, path, data)?,
        "OptionCompare" => check_option_compare(obj, path, data)?,
        _ => {}
    }
    Ok(obj)
}

fn check_kpi_list(kpis: &Value, path: &str) -> Result<()> {
    let arr = kpis.as_array().ok_or_else(|| bad(path, "must be a list"))?;
    if arr.is_empty() || arr.len() > MAX_KPIS {
        return Err(bad(path, format!("takes 1-{MAX_KPIS} entries")));
    }
    for (i, item) in arr.iter().enumerate() {
        let kp = format!("{path}/{i}");
        let k = object(item, &kp)?;
        fields(k, &kp, &["label", "value", "delta", "tone"])?;
        text(
            required(k, &kp, "label")?,
            &format!("{kp}/label"),
            MAX_LABEL,
        )?;
        text(
            required(k, &kp, "value")?,
            &format!("{kp}/value"),
            MAX_LABEL,
        )?;
        if let Some(d) = k.get("delta") {
            text(d, &format!("{kp}/delta"), MAX_LABEL)?;
        }
        if let Some(t) = k.get("tone") {
            one_of(t, &format!("{kp}/tone"), TONES)?;
        }
    }
    Ok(())
}

fn check_series_list(series: &Value, path: &str) -> Result<()> {
    let arr = series
        .as_array()
        .ok_or_else(|| bad(path, "must be a list"))?;
    if arr.is_empty() || arr.len() > MAX_SERIES {
        return Err(bad(path, format!("takes 1-{MAX_SERIES} entries")));
    }
    for (i, pt) in arr.iter().enumerate() {
        let pp = format!("{path}/{i}");
        let p = object(pt, &pp)?;
        fields(p, &pp, &["label", "value", "secondary"])?;
        text(
            required(p, &pp, "label")?,
            &format!("{pp}/label"),
            MAX_LABEL,
        )?;
        let val = required(p, &pp, "value")?;
        if !val.as_f64().is_some_and(f64::is_finite) {
            return Err(bad(&format!("{pp}/value"), "must be a finite number"));
        }
        if let Some(sec) = p.get("secondary") {
            if !sec.as_f64().is_some_and(f64::is_finite) {
                return Err(bad(&format!("{pp}/secondary"), "must be a finite number"));
            }
        }
    }
    Ok(())
}

fn check_metric_strip(obj: &Map<String, Value>, path: &str, data: Option<&Value>) -> Result<()> {
    let items_ref = required(obj, path, "items")?;
    let items = resolve_data(items_ref, data, &format!("{path}/items"))?;
    check_kpi_list(items, &format!("{path}/items"))?;
    if let Some(w) = obj.get("window") {
        text(w, &format!("{path}/window"), MAX_ID)?;
    }
    if let Some(ws_ref) = obj.get("windows") {
        let ws = resolve_data(ws_ref, data, &format!("{path}/windows"))?;
        let arr = ws
            .as_array()
            .ok_or_else(|| bad(&format!("{path}/windows"), "must be a list"))?;
        if arr.is_empty() || arr.len() > MAX_WINDOWS {
            return Err(bad(
                &format!("{path}/windows"),
                format!("takes 1-{MAX_WINDOWS} entries"),
            ));
        }
        for (i, w) in arr.iter().enumerate() {
            let wp = format!("{path}/windows/{i}");
            let wo = object(w, &wp)?;
            fields(wo, &wp, &["window", "kpis", "series"])?;
            text(
                required(wo, &wp, "window")?,
                &format!("{wp}/window"),
                MAX_ID,
            )?;
            check_kpi_list(required(wo, &wp, "kpis")?, &format!("{wp}/kpis"))?;
            if let Some(s) = wo.get("series") {
                check_series_list(s, &format!("{wp}/series"))?;
            }
        }
    }
    Ok(())
}

fn check_mini_chart(obj: &Map<String, Value>, path: &str, data: Option<&Value>) -> Result<()> {
    let series_ref = required(obj, path, "data")?;
    let series = resolve_data(series_ref, data, &format!("{path}/data"))?;
    check_series_list(series, &format!("{path}/data"))?;
    if let Some(s) = obj.get("seriesLabel") {
        text(s, &format!("{path}/seriesLabel"), MAX_LABEL)?;
    }
    if let Some(s) = obj.get("secondaryLabel") {
        text(s, &format!("{path}/secondaryLabel"), MAX_LABEL)?;
    }
    Ok(())
}

fn check_breakdown(obj: &Map<String, Value>, path: &str, data: Option<&Value>) -> Result<()> {
    let items_ref = required(obj, path, "items")?;
    // Interactive breakdown items must bind via {"@path"} so button submission tracks edits.
    binding(items_ref, &format!("{path}/items"))?;
    let items = resolve_data(items_ref, data, &format!("{path}/items"))?;
    let arr = items
        .as_array()
        .ok_or_else(|| bad(&format!("{path}/items"), "must be a list"))?;
    if arr.len() < 2 || arr.len() > MAX_BREAKDOWN {
        return Err(bad(
            &format!("{path}/items"),
            format!("takes 2-{MAX_BREAKDOWN} entries"),
        ));
    }
    for (i, it) in arr.iter().enumerate() {
        let ip = format!("{path}/items/{i}");
        let io = object(it, &ip)?;
        fields(io, &ip, &["label", "amount"])?;
        text(
            required(io, &ip, "label")?,
            &format!("{ip}/label"),
            MAX_LABEL,
        )?;
        let amt = required(io, &ip, "amount")?;
        if !amt.as_f64().is_some_and(|n| n.is_finite() && n >= 0.0) {
            return Err(bad(
                &format!("{ip}/amount"),
                "must be a non-negative finite number",
            ));
        }
    }
    for opt_str in ["currency", "unit", "totalLabel"] {
        if let Some(v) = obj.get(opt_str) {
            text(v, &format!("{path}/{opt_str}"), MAX_LABEL)?;
        }
    }
    if let Some(t) = obj.get("target") {
        if !t.as_f64().is_some_and(|n| n.is_finite() && n >= 0.0) {
            return Err(bad(
                &format!("{path}/target"),
                "must be a non-negative finite number",
            ));
        }
    }
    Ok(())
}

fn check_data_table(obj: &Map<String, Value>, path: &str, data: Option<&Value>) -> Result<()> {
    let cols_val = required(obj, path, "columns")?;
    let cols = cols_val
        .as_array()
        .ok_or_else(|| bad(&format!("{path}/columns"), "must be a list"))?;
    if cols.is_empty() || cols.len() > MAX_COLUMNS {
        return Err(bad(
            &format!("{path}/columns"),
            format!("takes 1-{MAX_COLUMNS} entries"),
        ));
    }
    let mut col_keys: Vec<(&str, &str)> = Vec::with_capacity(cols.len());
    for (i, c) in cols.iter().enumerate() {
        let cp = format!("{path}/columns/{i}");
        let co = object(c, &cp)?;
        fields(co, &cp, &["key", "label", "kind", "sortable"])?;
        let kv = required(co, &cp, "key")?;
        ident(kv, &format!("{cp}/key"))?;
        let key = kv.as_str().unwrap_or_default();
        if col_keys.iter().any(|(seen, _)| *seen == key) {
            return Err(bad(&format!("{cp}/key"), format!("'{key}' is used twice")));
        }
        text(
            required(co, &cp, "label")?,
            &format!("{cp}/label"),
            MAX_LABEL,
        )?;
        let ckind = match co.get("kind") {
            Some(v) => {
                one_of(v, &format!("{cp}/kind"), COLUMN_KINDS)?;
                v.as_str().unwrap_or("text")
            }
            None => "text",
        };
        if let Some(s) = co.get("sortable") {
            boolean(s, &format!("{cp}/sortable"))?;
        }
        col_keys.push((key, ckind));
    }

    let filter_col = match obj.get("filterColumn") {
        Some(fc) => {
            let s = fc.as_str().unwrap_or_default();
            if !col_keys.iter().any(|(k, _)| *k == s) {
                return Err(bad(
                    &format!("{path}/filterColumn"),
                    format!("'{s}' must name a declared column key"),
                ));
            }
            Some(s)
        }
        None => None,
    };
    let disc_key = match obj.get("disclosureKey") {
        Some(dk) => {
            ident(dk, &format!("{path}/disclosureKey"))?;
            dk.as_str()
        }
        None => None,
    };
    if let Some(tc) = obj.get("totalCount") {
        if !tc.is_u64() {
            return Err(bad(
                &format!("{path}/totalCount"),
                "must be a non-negative integer",
            ));
        }
    }

    let rows_ref = required(obj, path, "rows")?;
    let rows = resolve_data(rows_ref, data, &format!("{path}/rows"))?;
    let row_arr = rows
        .as_array()
        .ok_or_else(|| bad(&format!("{path}/rows"), "must be a list"))?;
    if row_arr.len() > MAX_ROWS {
        return Err(bad(
            &format!("{path}/rows"),
            format!("takes at most {MAX_ROWS} entries"),
        ));
    }
    for (i, r) in row_arr.iter().enumerate() {
        let rp = format!("{path}/rows/{i}");
        let ro = object(r, &rp)?;
        for (rk, rv) in ro {
            let cell_path = format!("{rp}/{rk}");
            if let Some((_, ckind)) = col_keys.iter().find(|(k, _)| k == rk) {
                match rv {
                    Value::String(_) => text(rv, &cell_path, MAX_LABEL)?,
                    Value::Number(n) if n.as_f64().is_some_and(f64::is_finite) => {}
                    _ => return Err(bad(&cell_path, "cell must be a string or finite number")),
                }
                if *ckind == "issue" && !ident_ok(rv) {
                    return Err(bad(&cell_path, "issue cell must be a valid issue id"));
                }
            } else if let Some(base) = rk.strip_suffix("_tone") {
                if !col_keys.iter().any(|(k, ck)| *k == base && *ck == "status") {
                    return Err(bad(
                        &cell_path,
                        "tone override must match a declared status column",
                    ));
                }
                one_of(rv, &cell_path, TONES)?;
            } else if disc_key.is_some_and(|dk| dk == rk) {
                body(rv, &cell_path, MAX_TEXT)?;
            } else {
                return Err(bad(
                    &cell_path,
                    "is not a declared column or disclosure key",
                ));
            }
        }
        for (ck, _) in &col_keys {
            if !ro.contains_key(*ck) {
                return Err(bad(&format!("{rp}/{ck}"), "is required for every row"));
            }
        }
        if let Some(fc) = filter_col {
            if !ro.get(fc).is_some_and(Value::is_string) {
                return Err(bad(
                    &format!("{rp}/{fc}"),
                    "filterColumn cell must be a string",
                ));
            }
        }
    }
    Ok(())
}

fn check_option_compare(obj: &Map<String, Value>, path: &str, data: Option<&Value>) -> Result<()> {
    let opts_ref = required(obj, path, "options")?;
    let opts = resolve_data(opts_ref, data, &format!("{path}/options"))?;
    let arr = opts
        .as_array()
        .ok_or_else(|| bad(&format!("{path}/options"), "must be a list"))?;
    if arr.len() < 2 || arr.len() > MAX_COMPARE_OPTIONS {
        return Err(bad(
            &format!("{path}/options"),
            format!("takes 2-{MAX_COMPARE_OPTIONS} entries"),
        ));
    }
    let mut seen_ids: Vec<&str> = Vec::with_capacity(arr.len());
    for (i, o) in arr.iter().enumerate() {
        let op = format!("{path}/options/{i}");
        let oo = object(o, &op)?;
        fields(
            oo,
            &op,
            &[
                "id",
                "title",
                "badge",
                "badgeTone",
                "recommended",
                "details",
            ],
        )?;
        let idv = required(oo, &op, "id")?;
        ident(idv, &format!("{op}/id"))?;
        let id_s = idv.as_str().unwrap_or_default();
        if seen_ids.contains(&id_s) {
            return Err(bad(&format!("{op}/id"), format!("'{id_s}' is used twice")));
        }
        seen_ids.push(id_s);
        text(
            required(oo, &op, "title")?,
            &format!("{op}/title"),
            MAX_LABEL,
        )?;
        if let Some(b) = oo.get("badge") {
            text(b, &format!("{op}/badge"), MAX_LABEL)?;
        }
        if let Some(bt) = oo.get("badgeTone") {
            one_of(bt, &format!("{op}/badgeTone"), TONES)?;
        }
        if let Some(rec) = oo.get("recommended") {
            boolean(rec, &format!("{op}/recommended"))?;
        }
        let details = required(oo, &op, "details")?
            .as_array()
            .ok_or_else(|| bad(&format!("{op}/details"), "must be a list"))?;
        if details.is_empty() || details.len() > MAX_DETAILS {
            return Err(bad(
                &format!("{op}/details"),
                format!("takes 1-{MAX_DETAILS} entries"),
            ));
        }
        for (j, d) in details.iter().enumerate() {
            let dp = format!("{op}/details/{j}");
            let do_obj = object(d, &dp)?;
            fields(do_obj, &dp, &["label", "value"])?;
            text(
                required(do_obj, &dp, "label")?,
                &format!("{dp}/label"),
                MAX_LABEL,
            )?;
            text(
                required(do_obj, &dp, "value")?,
                &format!("{dp}/value"),
                MAX_LABEL,
            )?;
        }
    }
    Ok(())
}

fn v2_action(v: &Value, path: &str) -> Result<()> {
    let obj = object(v, path)?;
    if obj.contains_key("functionCall") {
        return Err(bad(
            &format!("{path}/functionCall"),
            "a surface button only sends an event; it runs no function",
        ));
    }
    fields(obj, path, &["event"])?;
    let p = format!("{path}/event");
    let event = object(required(obj, path, "event")?, &p)?;
    fields(event, &p, &["name", "context"])?;
    let name = required(event, &p, "name")?.as_str().unwrap_or_default();
    let ok = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-');
    if name.is_empty() || name.len() > MAX_ID || !name.chars().all(ok) {
        return Err(bad(&format!("{p}/name"), "must be 1-64 of [A-Za-z0-9._-]"));
    }
    let Some(ctx) = event.get("context") else {
        return Ok(());
    };
    let ctx = object(ctx, &format!("{p}/context"))?;
    if ctx.len() > MAX_CONTEXT {
        return Err(bad(
            &format!("{p}/context"),
            format!("takes at most {MAX_CONTEXT} keys"),
        ));
    }
    unreserved(&Value::Object(ctx.clone()), &format!("{p}/context"), 0)?;
    for (k, v) in ctx {
        let kp = format!("{p}/context/{k}");
        if k.is_empty() || k.len() > MAX_ID {
            return Err(bad(&kp, "key must be 1-64 characters"));
        }
        if !v.is_object() {
            return Err(bad(
                &kp,
                "must be a binding {\"@path\"} to a visible writable surface input, never a literal",
            ));
        }
        binding(v, &kp)?;
    }
    Ok(())
}

fn v2_tree<'a>(by_id: &[(&'a str, &'a Map<String, Value>)]) -> Result<Vec<&'a Map<String, Value>>> {
    let p = "/createSurface/components";
    let find = |id: &str| by_id.iter().find(|(k, _)| *k == id).map(|(_, c)| *c);
    let root = find("root").ok_or_else(|| bad(p, "needs a component with id 'root'"))?;
    let mut order = Vec::with_capacity(by_id.len());
    let mut seen: Vec<&str> = Vec::with_capacity(by_id.len());
    let mut stack: Vec<(&str, &Map<String, Value>, usize)> = vec![("root", root, 1)];
    while let Some((id, c, depth)) = stack.pop() {
        if seen.contains(&id) {
            return Err(bad(
                p,
                format!("'{id}' is placed twice; each component appears once"),
            ));
        }
        if depth > MAX_DEPTH {
            return Err(bad(p, format!("'{id}' is nested deeper than {MAX_DEPTH}")));
        }
        seen.push(id);
        order.push(c);
        let mut kids: Vec<&str> = match c.get("children").and_then(Value::as_array) {
            Some(list) => list.iter().filter_map(Value::as_str).collect(),
            None => c.get("child").and_then(Value::as_str).into_iter().collect(),
        };
        if kind(c) == "Button"
            && kids
                .first()
                .and_then(|k| find(k))
                .is_some_and(|l| kind(l) != "Text")
        {
            return Err(bad(
                p,
                format!("Button '{id}' must label itself with a Text"),
            ));
        }
        kids.reverse();
        for k in kids {
            let child = find(k)
                .ok_or_else(|| bad(p, format!("'{id}' refers to '{k}', which is not defined")))?;
            stack.push((k, child, depth + 1));
        }
    }
    match by_id.iter().find(|(id, _)| !seen.contains(id)) {
        Some((id, _)) => Err(bad(p, format!("'{id}' is not under 'root'"))),
        None => Ok(order),
    }
}

fn v2_answers_what_it_shows(by_id: &[(&str, &Map<String, Value>)]) -> Result<()> {
    let writable: Vec<&str> = by_id
        .iter()
        .filter(|(_, c)| kind(c) == "Breakdown")
        .filter_map(|(_, c)| c.get("items")?.get("@path")?.as_str())
        .collect();
    for (id, c) in by_id.iter().filter(|(_, c)| kind(c) == "Button") {
        let ctx = c
            .get("action")
            .and_then(|a| a["event"]["context"].as_object());
        for (k, v) in ctx.into_iter().flatten() {
            let path = v["@path"].as_str().unwrap_or_default();
            if !writable.contains(&path) {
                return Err(bad(
                    "/createSurface/components",
                    format!(
                        "Button '{id}' context '{k}' must bind a rendered Breakdown input, not hidden data"
                    ),
                ));
            }
        }
    }
    Ok(())
}

fn v2_fallback(order: &[&Map<String, Value>], data: Option<&Value>) -> String {
    let mut lines: Vec<String> = Vec::new();
    let button_labels: Vec<&str> = order
        .iter()
        .filter(|c| kind(c) == "Button")
        .filter_map(|c| c.get("child").and_then(Value::as_str))
        .collect();

    for &c in order {
        match kind(c) {
            "Text" => {
                if c.get("id")
                    .and_then(Value::as_str)
                    .is_some_and(|id| button_labels.contains(&id))
                {
                    continue;
                }
                if let Some(t) = c
                    .get("text")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    lines.push(t.to_string());
                }
            }
            "MetricStrip" => {
                if let Ok(items) = resolve_data(&c["items"], data, "/items") {
                    if let Some(arr) = items.as_array() {
                        for k in arr {
                            let label = k["label"].as_str().unwrap_or_default();
                            let val = k["value"].as_str().unwrap_or_default();
                            let delta = k.get("delta").and_then(Value::as_str).unwrap_or("");
                            if delta.is_empty() {
                                lines.push(format!("- {label}: {val}"));
                            } else {
                                lines.push(format!("- {label}: {val} ({delta})"));
                            }
                        }
                    }
                }
            }
            "Breakdown" => {
                if let Ok(items) = resolve_data(&c["items"], data, "/items") {
                    if let Some(arr) = items.as_array() {
                        let currency = c.get("currency").and_then(Value::as_str).unwrap_or("");
                        let unit = c.get("unit").and_then(Value::as_str).unwrap_or("");
                        for it in arr {
                            let label = it["label"].as_str().unwrap_or_default();
                            let amt = it["amount"].as_f64().unwrap_or(0.0);
                            let formatted = if !currency.is_empty() {
                                format!("{currency} {amt}")
                            } else if !unit.is_empty() {
                                format!("{amt} {unit}")
                            } else {
                                format!("{amt}")
                            };
                            lines.push(format!("- {label}: {formatted}"));
                        }
                    }
                }
            }
            "DataTable" => {
                if let (Some(cols), Ok(rows)) = (
                    c.get("columns").and_then(Value::as_array),
                    resolve_data(&c["rows"], data, "/rows"),
                ) {
                    if let Some(arr) = rows.as_array() {
                        for r in arr {
                            let parts: Vec<String> = cols
                                .iter()
                                .filter_map(|col| {
                                    let k = col["key"].as_str()?;
                                    let lbl = col["label"].as_str().unwrap_or(k);
                                    let val = match &r[k] {
                                        Value::String(s) => s.clone(),
                                        Value::Number(n) => n.to_string(),
                                        _ => String::new(),
                                    };
                                    Some(format!("{lbl}: {val}"))
                                })
                                .collect();
                            lines.push(format!("- {}", parts.join(" · ")));
                        }
                    }
                }
            }
            "OptionCompare" => {
                if let Ok(opts) = resolve_data(&c["options"], data, "/options") {
                    if let Some(arr) = opts.as_array() {
                        for o in arr {
                            let title = o["title"].as_str().unwrap_or_default();
                            let badge = o.get("badge").and_then(Value::as_str).unwrap_or("");
                            let details: Vec<String> = o["details"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter_map(|d| {
                                    Some(format!(
                                        "{}: {}",
                                        d["label"].as_str()?,
                                        d["value"].as_str()?
                                    ))
                                })
                                .collect();
                            let head = if badge.is_empty() {
                                title.to_string()
                            } else {
                                format!("{title} ({badge})")
                            };
                            lines.push(format!("- {head}: {}", details.join(", ")));
                        }
                    }
                }
            }
            _ => {}
        }
    }

    let mut out = lines.join("\n");
    if out.len() > MAX_FALLBACK {
        let mut end = MAX_FALLBACK;
        while !out.is_char_boundary(end) {
            end -= 1;
        }
        out.truncate(end);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn compiles_and_checks_all_beyond_form_kinds() {
        let metrics = compile(&json!({
            "kind": "metrics",
            "id": "q4-ops",
            "title": "Q4 Operations",
            "window": "30d",
            "kpis": [
                {"label": "Revenue", "value": "HK$1.42M", "delta": "+14%", "tone": "ok"}
            ],
            "series": [{"label": "W1", "value": 280, "secondary": 96}]
        }))
        .expect("metrics compiles");
        assert!(metrics.fallback.contains("Q4 Operations"));
        assert!(metrics.fallback.contains("Revenue: HK$1.42M (+14%)"));

        let breakdown = compile(&json!({
            "kind": "breakdown",
            "id": "budget",
            "title": "December Budget",
            "currency": "HKD",
            "items": [
                {"label": "Search", "amount": 72000},
                {"label": "Social", "amount": 50400}
            ]
        }))
        .expect("breakdown compiles");
        assert!(breakdown.fallback.contains("Search: HKD 72000"));

        let table = compile(&json!({
            "kind": "table",
            "id": "blockers",
            "title": "Launch Blockers",
            "filterColumn": "status",
            "disclosureKey": "note",
            "columns": [
                {"key": "issue", "label": "Issue", "kind": "issue"},
                {"key": "status", "label": "Status", "kind": "status"}
            ],
            "rows": [
                {"issue": "CAD-418", "status": "Blocked", "status_tone": "fail", "note": "Waiting"}
            ]
        }))
        .expect("table compiles");
        assert!(table.fallback.contains("Issue: CAD-418"));

        let compare = compile(&json!({
            "kind": "compare",
            "id": "cutoff",
            "title": "Shipping Cutoff",
            "options": [
                {"id": "a", "title": "Dec 18", "badge": "Recommended", "badgeTone": "ok", "recommended": true, "details": [{"label": "SLA", "value": "97.8%"}]},
                {"id": "b", "title": "Dec 21", "details": [{"label": "SLA", "value": "91.2%"}]}
            ]
        }))
        .expect("compare compiles");
        assert!(compare
            .fallback
            .contains("Dec 18 (Recommended): SLA: 97.8%"));
    }

    #[test]
    fn refuses_hidden_context_reserved_keys_and_url_fields() {
        let hidden = json!({
            "version": "1.0",
            "createSurface": {
                "surfaceId": "bad",
                "catalogId": CHAT_V2_CATALOG,
                "dataModel": {"secret": "x", "items": [{"label": "A", "amount": 1}, {"label": "B", "amount": 2}]},
                "components": [
                    {"id": "root", "component": "Column", "children": ["bk", "btn"]},
                    {"id": "bk", "component": "Breakdown", "items": {"@path": "/items"}},
                    {"id": "btn", "component": "Button", "child": "lbl", "action": {"event": {"name": "answer", "context": {"s": {"@path": "/secret"}}}}},
                    {"id": "lbl", "component": "Text", "text": "Send"}
                ]
            }
        });
        assert!(check(&hidden).is_err());

        let reserved = json!({
            "kind": "compare",
            "options": [
                {"id": "a", "title": "A", "details": [{"label": "confirm_token", "value": "1"}]},
                {"id": "b", "title": "B", "details": [{"label": "x", "value": "2"}]}
            ]
        });
        // Check reserved key inside dataModel fails:
        let bad_dm = json!({
            "version": "1.0",
            "createSurface": {
                "surfaceId": "bad2",
                "catalogId": CHAT_V2_CATALOG,
                "dataModel": {"confirm_token": "leak", "kpis": [{"label": "A", "value": "1"}]},
                "components": [
                    {"id": "root", "component": "MetricStrip", "items": {"@path": "/kpis"}}
                ]
            }
        });
        assert!(check(&bad_dm).is_err());
        assert!(compile(&reserved).is_ok());

        let url_field = json!({
            "version": "1.0",
            "createSurface": {
                "surfaceId": "bad3",
                "catalogId": CHAT_V2_CATALOG,
                "dataModel": {"url": "https://evil.example", "kpis": [{"label": "A", "value": "1"}]},
                "components": [
                    {"id": "root", "component": "MetricStrip", "items": {"@path": "/kpis"}}
                ]
            }
        });
        assert!(check(&url_field).is_err());
    }
}
