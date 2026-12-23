//! 共享脚本的三方合并。行没有持久 ID，结构变化时不能仅凭数组位置覆盖。
use serde_json::{json, Value};

pub(super) fn normalize(mut data: Value) -> Result<Value, String> {
    let list = data.as_array_mut().ok_or("指令配置不是数组")?;
    if list.first().is_some_and(|m| m.get("type").is_none()) {
        data =
            json!([{"id":"quick_commands","type":"quick_commands","name":"快捷指令","pages":list}]);
    }
    for m in data.as_array().unwrap() {
        match m["type"].as_str() {
            Some("quick_commands") => {
                let pages = m["pages"]
                    .as_array()
                    .filter(|p| !p.is_empty())
                    .ok_or("快捷指令缺少页签")?;
                for p in pages {
                    let rows = p["commands"].as_array().ok_or("页签缺少指令列表")?;
                    if !p["name"].is_string()
                        || rows.iter().any(|r| {
                            !r["command"].is_string()
                                || ["enabled", "enter", "hex"]
                                    .iter()
                                    .any(|key| r.get(*key).is_some_and(|v| !v.is_boolean()))
                                || r.get("note").is_some_and(|v| !v.is_string())
                                || r.get("delay_ms")
                                    .is_some_and(|v| v.as_u64().is_none_or(|n| n > u32::MAX as u64))
                        })
                    {
                        return Err("快捷指令内容格式错误".into());
                    }
                }
            }
            Some("data_processing") => {
                let tools = m["tools"].as_array().ok_or("数据处理缺少工具列表")?;
                for tool in tools {
                    if !tool["kind"].is_string()
                        || tool.get("config").is_some_and(|v| !v.is_object())
                    {
                        return Err("数据处理工具格式错误".into());
                    }
                    if let Some(templates) = tool.get("templates") {
                        let items = templates.as_array().ok_or("数据处理模板格式错误")?;
                        if items
                            .iter()
                            .any(|t| !t.is_object() || !t["name"].is_string())
                        {
                            return Err("数据处理模板缺少名称".into());
                        }
                    }
                }
            }
            None => return Err("脚本模块缺少类型".into()),
            _ => {}
        }
    }
    Ok(data)
}

fn identity(v: &Value) -> (&Value, &Value) {
    (&v["type"], &v["id"])
}

// 首次迁移没有共同基线。保留经典版页签，原生版不同的同名页签、模板另起名字。
pub(super) fn initial(mut a: Value, b: &Value) -> Value {
    let dest = a.as_array_mut().unwrap();
    for m in b.as_array().unwrap() {
        let Some(existing) = dest.iter_mut().find(|v| {
            if matches!(
                m["type"].as_str(),
                Some("quick_commands" | "data_processing")
            ) {
                v["type"] == m["type"]
            } else {
                identity(v) == identity(m)
            }
        }) else {
            dest.push(m.clone());
            continue;
        };
        match m["type"].as_str() {
            Some("quick_commands") => {
                let pages = existing["pages"].as_array_mut().unwrap();
                for page in m["pages"].as_array().unwrap() {
                    let populated = |p: &Value| {
                        p["commands"].as_array().is_some_and(|rows| {
                            rows.iter().any(|r| {
                                r["command"].as_str().is_some_and(|s| !s.trim().is_empty())
                                    || r["note"].as_str().is_some_and(|s| !s.is_empty())
                            })
                        })
                    };
                    if let Some(old) = pages.iter_mut().find(|p| p["name"] == page["name"]) {
                        if !populated(old) && populated(page) {
                            *old = page.clone();
                            continue;
                        }
                        if !populated(page) {
                            continue;
                        }
                    }
                    append_named(pages, page);
                }
            }
            Some("data_processing") => {
                let tools = existing["tools"].as_array_mut().unwrap();
                for tool in m["tools"].as_array().unwrap() {
                    if let Some(old) = tools.iter_mut().find(|t| t["kind"] == tool["kind"]) {
                        if let Some(templates) = tool["templates"].as_array() {
                            if old["templates"].is_null() {
                                old["templates"] = json!([]);
                            }
                            if let Some(dst) = old["templates"].as_array_mut() {
                                for t in templates {
                                    append_named(dst, t);
                                }
                            }
                        }
                    } else {
                        tools.push(tool.clone());
                    }
                }
            }
            _ => {}
        }
    }
    a
}
fn append_named(items: &mut Vec<Value>, v: &Value) {
    if items.contains(v) {
        return;
    }
    let mut copy = v.clone();
    let name = v["name"].as_str().unwrap_or("导入");
    let mut n = 1;
    while items.iter().any(|i| i["name"] == copy["name"]) {
        copy["name"] = json!(format!("{name} (GPUI {n})"));
        n += 1;
    }
    items.push(copy);
}

pub(super) fn merge(base: &Value, local: &Value, disk: &Value, key: &str) -> Result<Value, ()> {
    if local == base || local == disk {
        return Ok(disk.clone());
    }
    if disk == base {
        return Ok(local.clone());
    }
    // 同一条指令的内容与发送选项不可拼接成双方都未确认过的命令。
    if key == "row" {
        return Err(());
    }
    match (base, local, disk) {
        (Value::Object(b), Value::Object(l), Value::Object(d)) => {
            let mut result = d.clone();
            for (k, v) in l {
                let before = b.get(k);
                let now = d.get(k);
                if Some(v) == before {
                    continue;
                }
                if now == before {
                    result.insert(k.clone(), v.clone());
                } else if now != Some(v) {
                    result.insert(k.clone(), merge(before.ok_or(())?, v, now.ok_or(())?, k)?);
                }
            }
            for (k, v) in b {
                if !l.contains_key(k) {
                    if d.get(k).is_some_and(|other| other != v) {
                        return Err(());
                    }
                    result.remove(k);
                }
            }
            Ok(Value::Object(result))
        }
        (Value::Array(b), Value::Array(l), Value::Array(d)) => {
            if b.len() != l.len() || b.len() != d.len() {
                return Err(());
            }
            let mut out = Vec::new();
            for ((x, y), z) in b.iter().zip(l).zip(d) {
                let stable = match key {
                    "modules" => identity(x) == identity(y) && identity(x) == identity(z),
                    "tools" => x["kind"] == y["kind"] && x["kind"] == z["kind"],
                    "pages" | "templates" => x["name"] == y["name"] && x["name"] == z["name"],
                    "commands" => true,
                    _ => false,
                };
                if !stable {
                    return Err(());
                }
                out.push(merge(
                    x,
                    y,
                    z,
                    if key == "commands" { "row" } else { "item" },
                )?);
            }
            Ok(Value::Array(out))
        }
        _ => Err(()),
    }
}
