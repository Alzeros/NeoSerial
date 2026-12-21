//! 发布机用客户端的同一份校验器验证已签名文件，再生成独立更新清单。
use neoserial_core::ui_logic::updater::{
    check_signed_filename, validate_manifest_and_select_asset, verify_minisign_signature,
    GpuiUpdateAsset, GpuiUpdateManifest, UpdateAssetKind, UpdateChannelConfig, GPUI_CHANNEL,
    GPUI_PRODUCT, MAX_UPDATE_ARTIFACT_BYTES,
};
use std::{env, fs, path::PathBuf};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = PathBuf::from(env::args_os().nth(1).ok_or("missing artifact directory")?);
    let version = env!("CARGO_PKG_VERSION");
    let tag = env::var("RELEASE_TAG")?;
    if tag != format!("gpui-v{version}") && (tag != format!("v{version}") || version.contains('-'))
    {
        return Err("release tag mismatch".into());
    }
    let repo = env::var("GITHUB_REPOSITORY")?;
    let config = UpdateChannelConfig::default_gpui();
    let filename = format!("NeoSerial-GPUI_{version}_x64-portable.exe");
    let signature = fs::read_to_string(dir.join(format!("{filename}.sig")))?;
    let payload = fs::read(dir.join(&filename))?;
    if payload.is_empty() || payload.len() as u64 > MAX_UPDATE_ARTIFACT_BYTES {
        return Err("invalid GPUI executable size".into());
    }
    let trusted = verify_minisign_signature(&config.pubkey, signature.trim(), &payload)?;
    check_signed_filename(&trusted, &filename)?;
    let asset = GpuiUpdateAsset {
        url: format!("https://github.com/{repo}/releases/download/{tag}/{filename}"),
        signature: signature.trim().into(),
        sha256: Some(neoserial_core::ui_logic::updater::sha256_hex(&payload)),
        filename: Some(filename),
        kind: UpdateAssetKind::PortableExe,
    };
    let manifest = GpuiUpdateManifest {
        channel: GPUI_CHANNEL.into(),
        product: GPUI_PRODUCT.into(),
        version: version.into(),
        notes: env::var("RELEASE_NOTES").unwrap_or_default(),
        pub_date: chrono::Utc::now().to_rfc3339(),
        platforms: [(config.target_key.clone(), asset)].into(),
    };
    validate_manifest_and_select_asset(&manifest, "0.0.0-0", &config.target_key, false)?
        .ok_or("invalid release version")?;
    fs::write(
        dir.join("latest-gpui.json"),
        serde_json::to_vec_pretty(&manifest)?,
    )?;
    Ok(())
}
