//! Rebase a locally edited schema-2 document onto the committed head. Only
//! stable IDs cross this boundary. No transport, credentials or UI state.
use serde_json::{Map, Value};
use std::collections::BTreeSet;

const LAYERS: [&str; 3] = ["rectangles", "connectors", "groups"];
const TABLES: [&str; 11] = [
    "rectangles",
    "connectors",
    "groups",
    "notes",
    "marks",
    "styles",
    "runs",
    "angles",
    "media",
    "links",
    "assets",
];

fn choose<T: PartialEq>(base: T, local: T, head: T) -> Option<T> {
    if local == base || local == head {
        Some(head)
    } else if head == base {
        Some(local)
    } else {
        None
    }
}

fn order<'a>(v: &'a Value, layer: &str) -> Option<Vec<&'a str>> {
    let ids: Vec<_> = v
        .get("order")?
        .get(layer)?
        .as_array()?
        .iter()
        .map(Value::as_str)
        .collect::<Option<_>>()?;
    let rows = v.get(layer)?.as_object()?;
    if ids.len() != rows.len()
        || ids.iter().collect::<BTreeSet<_>>().len() != ids.len()
        || ids.iter().any(|id| !rows.contains_key(*id))
    {
        return None;
    }
    Some(ids)
}

fn layer_order(
    layer: &str,
    [base, local, head]: [&Value; 3],
    rows: &Map<String, Value>,
) -> Option<Value> {
    let b = order(base, layer)?;
    let l = order(local, layer)?;
    let h = order(head, layer)?;
    if let Some(ids) = choose(&b, &l, &h) {
        return Some(serde_json::json!(ids));
    }
    // Concurrent append/delete. Refuse ambiguous concurrent moves or insertions.
    let old: BTreeSet<_> = b.iter().copied().collect();
    for (ids, doc) in [(&l, local), (&h, head)] {
        let kept = b.iter().filter(|id| doc[layer].get(**id).is_some());
        if !kept.eq(ids.iter().take_while(|id| old.contains(**id))) {
            return None;
        }
    }
    let mut seen = BTreeSet::new();
    let ids: Vec<_> = h
        .into_iter()
        .chain(l)
        .filter(|id| rows.contains_key(*id) && seen.insert(*id))
        .collect();
    (ids.len() == rows.len()).then(|| serde_json::json!(ids))
}

fn merge([base, local, head]: [&Value; 3]) -> Option<Value> {
    let mut out = serde_json::json!({"order":{}});
    for key in ["title", "pageVersion"] {
        out[key] = choose(base.get(key)?, local.get(key)?, head.get(key)?)?.clone();
    }
    for table in TABLES {
        let b = base.get(table)?.as_object()?;
        let l = local.get(table)?.as_object()?;
        let h = head.get(table)?.as_object()?;
        let mut rows = Map::new();
        for id in b
            .keys()
            .chain(l.keys())
            .chain(h.keys())
            .collect::<BTreeSet<_>>()
        {
            if let Some(row) = choose(b.get(id), l.get(id), h.get(id))? {
                if table == "assets" && b.get(id).is_some_and(|old| old != row) {
                    return None;
                }
                rows.insert(id.clone(), row.clone());
            }
        }
        if LAYERS.contains(&table) {
            out["order"][table] = layer_order(table, [base, local, head], &rows)?;
        }
        out[table] = Value::Object(rows);
    }
    // Text ranges and their backing string must come from a coherent edit.
    for id in out["runs"]
        .as_object()?
        .keys()
        .chain(base["runs"].as_object()?.keys())
    {
        choose(
            (&base["notes"][id], &base["runs"][id]),
            (&local["notes"][id], &local["runs"][id]),
            (&head["notes"][id], &head["runs"][id]),
        )?;
    }
    let frames = out["rectangles"].as_object()?;
    let links = out["connectors"].as_object()?;
    for table in &TABLES[3..10] {
        for id in out[table].as_object()?.keys() {
            if !frames.contains_key(id) && !links.contains_key(id) {
                return None;
            }
        }
    }
    for edge in links.values() {
        for port in ["start", "end"] {
            frames.get(edge.get(port)?.get("rect")?.as_str()?)?;
        }
    }
    let mut grouped = BTreeSet::new();
    for group in out["groups"].as_object()?.values() {
        for member in group.get("members")?.as_array()? {
            let id = member.as_str()?;
            if !grouped.insert(id) || !frames.contains_key(id) {
                return None;
            }
        }
    }
    Some(out)
}

fn rebase(input: &[u8]) -> Option<Vec<u8>> {
    if input.len() > 25 * 1024 * 1024 {
        return None;
    }
    let docs: [Value; 3] = serde_json::from_slice(input).ok()?;
    let bytes = serde_json::to_vec(&merge(docs.each_ref())?).ok()?;
    (bytes.len() <= 8_388_608).then_some(bytes)
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn rebase_folio(input: &[u8]) -> Result<Vec<u8>, String> {
    rebase(input).ok_or_else(|| "Conflicting Folio edits".into())
}

#[cfg(not(target_arch = "wasm32"))]
#[unsafe(no_mangle)]
unsafe extern "C" fn aven_folio_rebase(
    input: *const u8,
    len: usize,
    out: *mut u8,
    capacity: usize,
) -> usize {
    if input.is_null() || out.is_null() || len > 25 * 1024 * 1024 {
        return 0;
    }
    std::panic::catch_unwind(|| {
        let bytes = unsafe { std::slice::from_raw_parts(input, len) };
        let Some(result) = rebase(bytes) else {
            return 0;
        };
        if result.len() > capacity {
            return 0;
        }
        unsafe {
            std::ptr::copy_nonoverlapping(result.as_ptr(), out, result.len());
        }
        result.len()
    })
    .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn page_compatibility_rebase_keeps_stable_ids_and_references() {
        let base: Value =
            serde_json::from_slice(include_bytes!("../fixtures/folio/checkpoint.json")).unwrap();
        let first = base["order"]["rectangles"][0].as_str().unwrap();
        let second = base["order"]["rectangles"][1].as_str().unwrap();
        let mut local = base.clone();
        local["notes"][first] = json!("Edited");
        let mut head = base.clone();
        head["rectangles"][second]["origin"] = json!([340, 100]);
        let input = serde_json::to_vec(&[&base, &local, &head]).unwrap();
        let merged: Value = serde_json::from_slice(&rebase(&input).unwrap()).unwrap();
        head["notes"][first] = json!("Edited");
        assert_eq!(merged, head);
    }

    fn fixture() -> Value {
        let mut v = json!({"title":"Base","pageVersion":3,"order":{"rectangles":["a"],"connectors":[],"groups":[]}});
        for name in TABLES {
            v[name] = json!({});
        }
        v["rectangles"]["a"] = json!({"origin":[1,2]});
        v["notes"]["a"] = json!("Hello");
        v
    }
    #[test]
    fn concurrent_append_and_independent_components() {
        let b = fixture();
        let (mut l, mut h) = (b.clone(), b.clone());
        for (doc, id) in [(&mut l, "b"), (&mut h, "c")] {
            doc["rectangles"][id] = json!({});
            doc["order"]["rectangles"] = json!(["a", id]);
        }
        l["notes"]["a"] = json!("Edited");
        h["rectangles"]["a"]["origin"] = json!([3, 4]);
        let m = merge([&b, &l, &h]).unwrap();
        assert_eq!(m["order"]["rectangles"], json!(["a", "c", "b"]));
        assert_eq!(m["notes"], l["notes"]);
        assert_eq!(m["rectangles"]["a"], h["rectangles"]["a"]);
        assert_eq!(merge([&b, &l, &l]).unwrap(), l);
    }
    #[test]
    fn reject_overlap_dangling_references_and_split_text() {
        let b = fixture();
        let (mut l, mut h) = (b.clone(), b.clone());
        l["notes"]["a"] = json!("Local");
        h["notes"]["a"] = json!("Remote");
        assert!(merge([&b, &l, &h]).is_none());
        h = b.clone();
        h["runs"]["a"] = json!([]);
        assert!(merge([&b, &l, &h]).is_none());
        h = b.clone();
        h["rectangles"] = json!({});
        h["notes"] = json!({});
        h["order"]["rectangles"] = json!([]);
        l = b.clone();
        l["connectors"]["x"] = json!({"start":{"rect":"a"},"end":{"rect":"a"}});
        l["order"]["connectors"] = json!(["x"]);
        assert!(merge([&b, &l, &h]).is_none());
    }
}
