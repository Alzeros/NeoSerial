//! 对照文件由 v0.3.13 的 codec.ts、sms.ts、dataProcessing.ts 在 Node 中直接执行生成。
//! 测试本身无 Node、网络、设备或窗口依赖。
use neoserial_core::dataproc::{codec_tool::*, sms_pdu, ui_model::*};
use neoserial_core::{
    config::settings::{CodecTextEncoding, Settings, SmsDefaultEncoding},
    ui_logic::scripts::ScriptBook,
};
use serde_json::{json, Value};
use std::sync::LazyLock;
static CASES: LazyLock<Value> =
    LazyLock::new(|| serde_json::from_str(include_str!("fixtures/m06.json")).unwrap());

#[test]
fn legacy_tool_merge_preserves_drafts_and_unknown_fields() {
    let mut current = ScriptBook::default();
    current.tool_mut(Tool::Codec)["config"]["input"] = json!("保留草稿");
    current.pages[0].commands[0].command = "AT".into();
    let module = json!({"type":"data_processing","id":"data_processing","tools":[
        {"id":"sms","kind":"sms","config":{"mode":"parse","pdu_input":"0002"},"future":42},
        {"id":"future","kind":"future","opaque":[1,2]}
    ]});
    let merged = ScriptBook::import(vec![module], &current).unwrap();
    assert_eq!(merged.pages[0].commands[0].command, "AT");
    assert_eq!(merged.tool(Tool::Codec)["config"]["input"], "保留草稿");
    assert_eq!(merged.tool(Tool::Sms)["future"], 42);
    assert_eq!(merged.modules()[1]["tools"][2]["opaque"], json!([1, 2]));
    assert_eq!(
        ScriptBook::import(merged.modules(), &current).unwrap(),
        merged
    );
    let broken = json!({"type":"data_processing","tools":[{"kind":"frame_builder","config":{"data":false}}]});
    assert!(ScriptBook::import(vec![broken], &current).is_err());
}

fn assert_output<T: serde::Serialize>(case: &Value, result: Result<T, String>) {
    match result {
        Ok(output) => assert_eq!(json!(output), case["result"], "{case}"),
        Err(e) => assert_eq!(e, case["error"], "{case}"),
    }
}

#[test]
fn codec_results_errors_and_fill_match_legacy() {
    for case in CASES["codec"].as_array().unwrap() {
        let result = convert(&serde_json::from_value(case["config"].clone()).unwrap());
        if let Ok(out) = &result {
            assert_eq!(json!(out.send_payload()), case["send"], "{case}");
        }
        assert_output(case, result);
    }
}

#[test]
fn full_byte_escape_long_base64_and_strict_gbk() {
    let mut cfg = CodecConfig {
        operation: Operation::TextToHex,
        input: "你好€".into(),
        format: Format::Text,
        encoding: CodecTextEncoding::Gbk,
    };
    assert_eq!(convert(&cfg).unwrap().value, "C4 E3 BA C3 80");
    cfg.input = "🙂".into();
    assert!(convert(&cfg).is_err());
    let all = (0..=255)
        .map(|n| format!("{n:02X}"))
        .collect::<Vec<_>>()
        .join(" ");
    cfg.input = all.clone();
    cfg.operation = Operation::HexToEscaped;
    cfg.input = convert(&cfg).unwrap().value;
    cfg.operation = Operation::EscapedToHex;
    assert_eq!(convert(&cfg).unwrap().value, all);
    cfg.operation = Operation::Base64Encode;
    cfg.format = Format::Hex;
    cfg.input = all.repeat(512);
    let encoded = convert(&cfg).unwrap();
    cfg.operation = Operation::Base64Decode;
    cfg.input = encoded.value;
    assert_eq!(convert(&cfg).unwrap().byte_length, 256 * 512);
}

#[test]
fn generated_pdu_and_cmgs_lengths_match_legacy() {
    for case in CASES["generate"].as_array().unwrap() {
        assert_output(
            case,
            sms_pdu::generate(&serde_json::from_value(case["config"].clone()).unwrap()),
        );
    }
}

#[test]
fn parse_and_reassemble_match_legacy() {
    for case in CASES["parse"].as_array().unwrap() {
        assert_output(case, sms_pdu::parse(case["input"].as_str().unwrap()));
    }
    for case in CASES["batch"].as_array().unwrap() {
        assert_eq!(
            json!(sms_pdu::parse_batch(case["input"].as_str().unwrap())),
            case["result"],
            "{case}"
        );
    }
}

#[test]
fn gsm_offsets_and_limits() {
    for n in 0..=330 {
        let text = "A€@^\n".repeat(66).chars().take(n).collect::<String>();
        let mut cfg = sms_pdu::SmsConfig {
            recipient: "1234".into(),
            text: text.clone(),
            ..Default::default()
        };
        let gen = sms_pdu::generate(&cfg).unwrap();
        let mut decoded = String::new();
        for part in gen.parts {
            let m = sms_pdu::parse(&part.pdu).unwrap();
            assert!((m.udl * 7).div_ceil(8) <= 140);
            decoded.push_str(m.text.as_deref().unwrap());
        }
        assert_eq!(decoded, text);
        cfg.validity_period = Some((n % 256) as i64);
        assert_eq!(
            sms_pdu::parse(&sms_pdu::generate(&cfg).unwrap().parts[0].pdu)
                .unwrap()
                .validity,
            Some(sms_pdu::relative_validity((n % 256) as u8))
        );
    }
    let cfg = sms_pdu::SmsConfig {
        recipient: "1234".into(),
        text: "A".repeat(153 * 255 + 1),
        ..Default::default()
    };
    assert!(sms_pdu::generate(&cfg).unwrap_err().contains("255"));
}

#[test]
fn migrate_frame_once_and_keep_user_templates() {
    let mut frame = CASES["frame"].clone();
    assert_eq!(ScriptBook::default().tool(Tool::Frame), &frame);
    for (algo, bytes) in [("crc32", 4), ("xor8", 1), ("sum8", 1), ("crc16_modbus", 2)] {
        let mut cfg = frame["config"].clone();
        cfg["header_hex"] = json!("AA 55");
        cfg["length"]["size"] = json!("two");
        cfg["checksum"]["algo"] = json!(algo);
        cfg["data"]["length"] = json!(15);
        cfg["data"]["length_basis"] = json!("whole_frame");
        normalize_frame_config(&mut cfg);
        assert_eq!(cfg["data"]["length"], 11 - bytes);
        let once = cfg.clone();
        normalize_frame_config(&mut cfg);
        assert_eq!(cfg, once);
    }
    let cfg = &mut frame["config"];
    cfg["header_hex"] = json!("GG");
    cfg["data"]["length_basis"] = json!("whole_frame");
    cfg["data"]["charset"] = json!("xyz");
    cfg["data"].as_object_mut().unwrap().remove("random_text");
    normalize_frame_config(cfg);
    assert_eq!(cfg["data"]["length_basis"], "whole_frame");
    assert_eq!(cfg["data"]["random_text"]["special_chars"], "xyz");
    assert_eq!(cfg["data"]["random_text"]["upper"], false);
    frame["template_seed_version"] = json!(0);
    frame["templates"] = json!([]);
    normalize_frame_tool(&mut frame);
    assert_eq!(frame["templates"].as_array().unwrap().len(), 1);
    frame["templates"] = json!([]);
    normalize_frame_tool(&mut frame);
    assert_eq!(frame["templates"], json!([]));
    frame["config"] = CASES["frame"]["config"].clone();
    save_template(&mut frame, "自定义").unwrap();
    frame["config"]["header_hex"] = json!("AB");
    load_template(&mut frame, 0).unwrap();
    assert_eq!(frame["config"]["header_hex"], "");
}

#[test]
fn frame_preview_and_payload_are_independent() {
    let mut cfg = CASES["frame"]["config"].clone();
    cfg["data"]["value"] = json!("41 00 43");
    cfg["header_hex"] = json!("55 AA");
    cfg["checksum"]["algo"] = json!("xor8");
    let ResultData::Frame(r) = process(Tool::Frame, cfg.clone()).unwrap() else {
        panic!()
    };
    assert_eq!(r.data_text(2), ("A·".into(), 3));
    assert_eq!(r.data_text(128), ("A·C".into(), 3));
    assert_eq!(
        r.send_payload(),
        SendPayload {
            hex: true,
            text: "55 AA 41 00 43 02".into()
        }
    );
    cfg["header_hex"] = json!("");
    cfg["checksum"]["algo"] = json!("none");
    cfg["data"]["value"] = json!("41 54 20");
    let ResultData::Frame(r) = process(Tool::Frame, cfg).unwrap() else {
        panic!()
    };
    assert_eq!(
        r.send_payload(),
        SendPayload {
            hex: false,
            text: "AT ".into()
        }
    );
}

#[test]
fn initialize_defaults_once_hide_without_mutating_and_restore() {
    let mut book = ScriptBook::default();
    let mut ui = Settings::default_settings().ui;
    ui.codec_default_encoding = CodecTextEncoding::Utf16be;
    ui.sms_default_encoding = SmsDefaultEncoding::Ucs2;
    ui.sms_default_validity_period = Some(170);
    ui.sms_default_smsc = " +123 ".into();
    for tool in [Tool::Codec, Tool::Sms] {
        assert!(tool.apply_defaults(book.tool_mut(tool), &ui, false));
        assert!(!tool.apply_defaults(book.tool_mut(tool), &ui, false));
    }
    assert_eq!(book.tool(Tool::Codec)["config"]["encoding"], "utf16be");
    let sms = book.tool_mut(Tool::Sms);
    sms["config"]["text"] = json!("保留");
    sms["config"]["recipient"] = json!("123");
    sms["config"]["smsc"] = json!("+987");
    sms.as_object_mut().unwrap().remove("defaults_applied");
    assert!(!Tool::Sms.apply_defaults(sms, &ui, false));
    assert_eq!(sms["config"]["smsc"], "+987");
    Tool::Sms.apply_defaults(sms, &ui, true);
    assert_eq!(sms["config"]["smsc"], "+123");
    assert_eq!(sms["config"]["text"], "保留");
    assert_eq!(sms["config"]["recipient"], "123");
    for fixed in ["content", "none", "text_to_hex", "hex_to_text"] {
        assert!(available(&[fixed.into()], fixed));
    }
    assert!(!available(&["base64_decode".into()], "base64_decode"));
}
