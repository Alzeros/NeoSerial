use serde_json::Value;
use tauri::Url;

use super::settings::UpdaterSettings;

pub(super) fn parse_source_url(value: &str) -> Result<Option<Url>, &'static str> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }
    let invalid = "请输入完整的 HTTP 或 HTTPS 更新地址";
    let url = Url::parse(value).map_err(|_| invalid)?;
    if !matches!(url.scheme(), "http" | "https") || !url.has_host() {
        return Err(invalid);
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("更新地址不能包含用户名或密码");
    }
    Ok(Some(url))
}

/// 在更新插件初始化前选择本次启动使用的源。
pub(crate) fn configure(config: &mut Value, settings: &mut UpdaterSettings) {
    let source = parse_source_url(&settings.source_url).unwrap_or_else(|error| {
        log::warn!("{error}，使用默认更新源");
        None
    });
    let applied_url = source.as_ref().map_or("", Url::as_str);
    if settings.applied_source_url != applied_url {
        // 旧进程在重启前仍可检查旧源。切到新源时再清掉缓存。
        settings.applied_source_url = applied_url.to_string();
        settings.last_check_at = 0;
        settings.checked_version.clear();
        settings.available_version.clear();
        settings.release_notes.clear();
    }

    let Some(source) = source else { return };
    let Some(endpoints) = config.get_mut("endpoints").and_then(Value::as_array_mut) else {
        return;
    };
    // 内置配置是 GitHub、镜像。自定义地址启用后，镜像先于 GitHub 回退。
    if endpoints.len() > 1 {
        endpoints.rotate_left(1);
    }
    endpoints.retain(|endpoint| endpoint.as_str() != Some(source.as_str()));
    endpoints.insert(0, Value::String(source.to_string()));
    config["dangerousInsecureTransportProtocol"] = Value::Bool(source.scheme() == "http");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packaged_config() -> Value {
        let app: Value = serde_json::from_str(include_str!("../../tauri.conf.json")).unwrap();
        app["plugins"]["updater"].clone()
    }

    #[test]
    fn default_and_invalid_saved_sources_use_packaged_config() {
        let packaged = packaged_config();
        for url in ["", "not a URL"] {
            let mut settings = UpdaterSettings {
                source_url: url.into(),
                ..Default::default()
            };
            let mut config = packaged.clone();
            configure(&mut config, &mut settings);
            assert_eq!(config, packaged);
        }
    }

    #[test]
    fn custom_source_is_preferred_and_keeps_the_signing_key() {
        let packaged = packaged_config();
        let original: tauri_plugin_updater::Config =
            serde_json::from_value(packaged.clone()).unwrap();
        let github = &original.endpoints[0];
        let mirror = &original.endpoints[1];
        for (source, http, fallbacks) in [
            (
                "http://updates.corp.example/neoserial/latest.json",
                true,
                vec![mirror.clone(), github.clone()],
            ),
            (mirror.as_str(), false, vec![github.clone()]),
        ] {
            let mut settings = UpdaterSettings {
                source_url: source.into(),
                ..Default::default()
            };
            let mut config = packaged.clone();
            configure(&mut config, &mut settings);
            let updater: tauri_plugin_updater::Config = serde_json::from_value(config).unwrap();
            let mut expected = vec![Url::parse(source).unwrap()];
            expected.extend(fallbacks);
            assert_eq!(updater.endpoints, expected);
            assert_eq!(updater.pubkey, original.pubkey);
            assert_eq!(updater.dangerous_insecure_transport_protocol, http);
            assert!(!updater.dangerous_accept_invalid_certs);
        }
    }

    #[test]
    fn switching_sources_clears_cached_checks_on_startup() {
        let url = "http://updates.corp.example/latest.json";
        let mut settings = UpdaterSettings {
            source_url: url.into(),
            last_check_at: 123,
            checked_version: "0.3.14".into(),
            available_version: "0.3.15".into(),
            release_notes: "Cached on a different source".into(),
            ..Default::default()
        };
        configure(&mut packaged_config(), &mut settings);
        assert_eq!(settings.applied_source_url, url);
        assert_eq!(settings.last_check_at, 0);
        assert!(settings.checked_version.is_empty());
        assert!(settings.available_version.is_empty());
        assert!(settings.release_notes.is_empty());

        settings.last_check_at = 456;
        configure(&mut packaged_config(), &mut settings);
        assert_eq!(settings.last_check_at, 456);

        settings.source_url.clear();
        configure(&mut packaged_config(), &mut settings);
        assert_eq!(settings.last_check_at, 0);
        assert!(settings.applied_source_url.is_empty());
    }
}
