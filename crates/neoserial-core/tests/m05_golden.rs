//! m05_suggest.json 来自 v0.3.13 的 src/lib/suggest.ts，比较条目顺序、来源、隐藏数量及多词查询。
use neoserial_core::config::settings::CommandIndexSettings;
use neoserial_core::ui_logic::{
    scripts::{Page, ScriptBook},
    suggest::*,
};
use serde_json::{json, Value};

#[test]
fn match_legacy_suggest_and_search_results() {
    let fixture: Value = serde_json::from_str(include_str!("fixtures/m05_suggest.json")).unwrap();
    let index = ManualIndex::build(
        serde_json::from_value(fixture["cache"].clone()).unwrap(),
        &[4],
    );
    let history: Vec<String> = serde_json::from_value(fixture["history"].clone()).unwrap();
    let groups: Vec<_> = index
        .entries
        .iter()
        .map(|e| (&e.key, e.records.iter().map(|r| r.id).collect::<Vec<_>>()))
        .collect();
    assert_eq!(json!(groups), fixture["groups"]);
    for case in fixture["results"].as_array().unwrap() {
        let cfg = &case["limits"];
        let prefs = CommandIndexSettings {
            suggest_min_chars: cfg["minChars"].as_u64().unwrap() as u32,
            suggest_ignore_at_prefix: cfg["ignoreAtPrefix"].as_bool().unwrap(),
            suggest_max_history: cfg["maxHistory"].as_u64().unwrap() as u32,
            suggest_max_manual: cfg["maxManual"].as_u64().unwrap() as u32,
            ..Default::default()
        };
        let result = index.suggest(case["q"].as_str().unwrap(), &history, &prefs, false);
        assert_eq!(
            json!(result.items.into_iter().map(|v| v.text).collect::<Vec<_>>()),
            case["items"],
            "{case}"
        );
        assert_eq!(result.hidden as u64, case["hidden"], "{case}");
    }
    for case in fixture["search"].as_array().unwrap() {
        let hits = index.search(case["q"].as_str().unwrap());
        assert_eq!(
            json!(hits
                .iter()
                .map(|&i| &index.entries[i].key)
                .collect::<Vec<_>>()),
            case["items"],
            "{case}"
        );
    }
}

#[test]
fn history_navigation_and_ime_priority() {
    use SuggestAction::*;
    let history: Vec<_> = (1..=54).map(|i| format!("AT+CMD{i}")).collect();
    let index = ManualIndex::default();
    let cfg = CommandIndexSettings {
        suggest_max_history: 0,
        ..Default::default()
    };
    let empty = index.suggest("", &history, &cfg, false);
    assert_eq!(empty.key("up", false, false, true), History);
    let mut list = index.suggest("", &history, &cfg, true);
    assert_eq!((list.items.len(), list.hidden), (50, 4));
    assert_eq!(list.key("enter", false, false, true), Pass);
    assert_eq!(list.key("up", false, false, true), Select(0));
    assert_eq!(list.key("tab", false, false, true), Accept(0));
    assert_eq!(list.key("tab", true, false, true), Pass);
    list.selected = Some(2);
    for key in ["up", "down", "tab", "enter", "escape"] {
        assert_eq!(list.key(key, false, true, true), Pass);
    }
    assert_eq!(list.key("down", false, false, true), Select(1));
    assert_eq!(list.key("enter", false, false, true), Accept(2));
    assert_eq!(list.key("escape", false, false, true), Dismiss);
    assert!(index
        .suggest(
            "",
            &history,
            &CommandIndexSettings {
                suggest_enabled: false,
                ..cfg
            },
            true
        )
        .items
        .is_empty());
}

#[test]
fn example_labels_are_never_sent() {
    assert_eq!(
        example_command("测试指令：AT+CSQ=?"),
        Some(("测试指令：", "AT+CSQ=?"))
    );
    assert_eq!(example_command("1. AT+CSQ"), Some(("1.", "AT+CSQ")));
    assert_eq!(example_command("> at+csq"), Some((">", "at+csq")));
    assert_eq!(example_command("Response: +CSQ: 20,99"), None);
    assert_eq!(example_command("OK"), None);
    assert_eq!(short_title("HTTP-HTTPS用户手册"), "HTTP-HT…");
    assert_eq!(short_title("手册"), "手册");
    assert_eq!(
        split_syntax("AT+A | AT+B; AT+C\r\n AT+D ").collect::<Vec<_>>(),
        ["AT+A", "AT+B", "AT+C", "AT+D"]
    );
    let command = serde_json::from_value(
        json!({"id":1,"document_id":1,"command":"AT+X","name":"+X","summary":"替代说明"}),
    )
    .unwrap();
    assert_eq!(display_name(&command), "替代说明");
}

#[test]
fn import_legacy_pages_preserves_templates_unknown_fields_and_order() {
    let mut modules = ScriptBook::default().modules();
    modules[1]["tools"][0]["templates"] = json!([{"name":"用户模板","config":{"new":true}}]);
    modules.push(json!({"id":"more","type":"future","values":[42]}));
    let stored = ScriptBook::import(modules.clone(), &ScriptBook::default()).unwrap();
    let mut book=ScriptBook::import(vec![json!({"name":"旧版","extra":3,"commands":[
        {"command":"AT","new":true},{"command":"BB","hex":true},{"command":"CC","enabled":false}]})],&stored).unwrap();
    book.pages[0].move_row(0, 2);
    let out = book.modules();
    assert_eq!(out[0]["pages"][0]["commands"][2]["new"], true);
    assert_eq!(out[0]["pages"][0]["extra"], 3);
    assert_eq!(out[1..], modules[1..]);
    assert_eq!(
        ScriptBook::import(out, &ScriptBook::default()).unwrap(),
        book
    );
    assert!(ScriptBook::import(vec![json!({"bad":1})], &book).is_err());
}

#[test]
fn quick_import_rejects_empty_and_tool_only_files_without_losing_the_draft() {
    let mut current = ScriptBook::default();
    current.pages[0].commands[0].command = "AT+KEEP".into();
    let empty = ScriptBook::default().modules();
    let tools = vec![empty[1].clone()];
    assert!(ScriptBook::import_commands(empty.clone(), &current).is_err());
    assert!(ScriptBook::import_commands(tools.clone(), &current).is_err());
    assert!(ScriptBook::import_commands(
        vec![json!({
            "name":"空白页", "commands":[{"command":"   "}]
        })],
        &current
    )
    .is_err());
    assert_eq!(current.pages[0].commands[0].command, "AT+KEEP");
    // 自动保存允许空草稿和独立的数据处理模块。
    assert!(ScriptBook::import(empty, &current).is_ok());
    assert!(ScriptBook::import(tools, &current).is_ok());
}

#[test]
fn invalid_hex_and_empty_defaults_never_start_a_sequence() {
    let mut page = Page::new(0);
    assert!(page.runnable().is_err());
    page.commands[1].command = "AT".into();
    page.commands[2].hex = true;
    page.commands[2].command = "4G".into();
    assert!(page.runnable().err().unwrap().contains("第 3 行"));
    page.commands[2].enabled = false;
    let run = page.runnable().unwrap();
    assert!(run[1].enabled);
    assert_eq!(run.iter().filter(|r| r.enabled).count(), 1);
}

#[tokio::test]
async fn json_and_ini_roundtrip_uneven_pages_with_notes_and_escaping() {
    use neoserial_core::services::sequence::{load_sequence_config, save_sequence_config};
    let mut book = ScriptBook::default();
    book.pages.push(Page::new(1));
    book.pages[0].name = "有 = 引号\"与\\斜线".into();
    book.pages[0].commands.truncate(2);
    let cmd = &mut book.pages[0].commands[0];
    cmd.command = " AT+TEST=\"\\x1A,值\" ".into();
    cmd.note = "中文\n备注".into();
    cmd.delay_ms = 25;
    cmd.enter = false;
    let dir = std::env::temp_dir().join(format!("neoserial-m05-formats-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for ext in ["ini", "json"] {
        let path = dir.join(format!("commands.{ext}"));
        let text = path.to_string_lossy().to_string();
        if ext == "ini" {
            std::fs::write(&path, book.ini()).unwrap();
        } else {
            save_sequence_config(text.clone(), book.modules())
                .await
                .unwrap();
        }
        let raw = load_sequence_config(text).await.unwrap();
        assert_eq!(
            ScriptBook::import(raw, &ScriptBook::default()).unwrap(),
            book
        );
        std::fs::remove_file(path).unwrap();
    }
    std::fs::remove_dir(dir).unwrap();
}
