use serde_json::{Map, Value, json};

use super::{
    CHAT_V2_CATALOG, MAX_BREAKDOWN, MAX_COLUMNS, MAX_COMPARE_OPTIONS, MAX_KPIS, MAX_ROWS,
    MAX_SERIES, MAX_WINDOWS, check,
};
use crate::agent_form::{self, Form, MAX_ID, MAX_LABEL, MAX_TEXT, ident_ok, refuse, spec_text};
use crate::error::Result;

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
