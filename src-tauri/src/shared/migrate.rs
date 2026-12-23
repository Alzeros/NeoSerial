use super::*;

struct Source {
    data: Value,
    history: Vec<String>,
    prefs: Value,
    key: Option<String>,
}

impl Source {
    fn read(dir: &Path, backup: &Path) -> Result<Self, String> {
        let load = |name: &str| -> Result<Option<Vec<u8>>, String> {
            let bytes = optional(&dir.join(name))?;
            if let Some(raw) = &bytes {
                fs::create_dir_all(backup).map_err(|e| e.to_string())?;
                let path = backup.join(name);
                if !path.try_exists().map_err(|e| e.to_string())? {
                    if name == "settings.json" {
                        let mut doc = parse(raw)?;
                        if let Some(fields) = doc["command_index"].as_object_mut() {
                            fields.remove("api_key");
                        }
                        write_json(&path, &doc)?;
                    } else {
                        atomic(&path, raw)?;
                    }
                }
            }
            Ok(bytes)
        };
        let data = load(SEQUENCE)?
            .map(|b| parse(&b))
            .transpose()?
            .unwrap_or(json!([]));
        let prefs = load("settings.json")?
            .map(|b| parse(&b))
            .transpose()?
            .unwrap_or(json!({}));
        let history = load(HISTORY)?
            .map(|b| serde_json::from_slice(&b).map_err(|e| e.to_string()))
            .transpose()?
            .unwrap_or_default();
        let key = if load(KEY)?.is_some() {
            match secret::read_user_key_at(&dir.join(KEY)) {
                secret::UserKey::Ok(k) => Some(k),
                _ => None,
            }
        } else {
            None
        };
        Ok(Self {
            data: merge::normalize(data)?,
            history,
            prefs: preferences(&prefs),
            key,
        })
    }
}

impl Store {
    pub(super) fn open(root: PathBuf, classic: &Path, native: &Path) -> Result<Self, String> {
        if !root.is_absolute()
            || root.starts_with(classic)
            || root.starts_with(native)
            || classic.starts_with(&root)
            || native.starts_with(&root)
        {
            return Err("共享目录必须独立于两个应用的数据目录".into());
        }
        fs::create_dir_all(&root).map_err(|e| e.to_string())?;
        let resolved = root.canonicalize().map_err(|e| e.to_string())?;
        for path in [classic, native] {
            if let Ok(source) = path.canonicalize() {
                if source.starts_with(&resolved) || resolved.starts_with(source) {
                    return Err("共享目录与旧数据目录重叠".into());
                }
            }
        }
        let mut db = Self {
            root,
            notice: String::new(),
            blocked: None,
        };
        let _guard = db.lock()?;
        let marker = db.root.join("migration-v1.json");
        if let Some(raw) = optional(&marker)? {
            let report = parse(&raw)?;
            if report["version"] != 1 {
                return Err("当前版本无法识别共享数据格式，已暂停写入".into());
            }
            db.notice = report["notice"].as_str().unwrap_or_default().to_owned();
            let mut errors = Vec::new();
            for result in [
                db.read_sequence().map(|_| ()),
                db.history().map(|_| ()),
                db.refresh(&mut Settings::default_settings()).map(|_| ()),
            ] {
                if let Err(error) = result {
                    errors.push(error);
                }
            }
            if !errors.is_empty() {
                db.notice = format!(
                    "部分共享文件异常，请检查 {}。{}",
                    db.root.display(),
                    errors.join("；")
                );
            }
            return Ok(db);
        }
        let backup = db.root.join("backup");
        let a = Source::read(classic, &backup.join("classic"))?;
        let b = Source::read(native, &backup.join("native"))?;
        let both = a.data != json!([]) && b.data != json!([]) && a.data != b.data;
        // 经典版已有设置优先。无配置时使用原生版，知识库按完整的地址/密钥对选择。
        let selected = if a.prefs == json!({}) { &b } else { &a };
        let alternate = if b.prefs == json!({}) { &a } else { &b };
        let mut settings = Settings::default_settings()
            .apply_patch(&alternate.prefs)?
            .apply_patch(&selected.prefs)?;
        let kb = if a.key.is_some()
            || (b.key.is_none()
                && a.prefs["command_index"]["base_url"]
                    .as_str()
                    .is_some_and(|s| !s.is_empty()))
        {
            &a
        } else {
            &b
        };
        settings.command_index.base_url = kb.prefs["command_index"]["base_url"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let mut history = Vec::new();
        for item in a.history.iter().chain(&b.history) {
            if !history.contains(item) {
                history.push(item.clone());
            }
        }
        history.truncate((settings.command_index.history_limit as usize).max(1));
        let conflict = both
            || (a.key.is_some() && b.key.is_some() && a.key != b.key)
            || (a.prefs != json!({}) && b.prefs != json!({}) && a.prefs != b.prefs);
        if conflict {
            db.notice="首次合并发现差异。已保留两版备份，同名不同内容的指令页和模板已分开保存。通用设置优先使用经典版，知识库优先使用有凭据的一方。".to_string();
        }
        let mut prefs = preferences(&json!(settings));
        if let Some(key) = &kb.key {
            prefs["credential"] = seal(&settings.command_index.effective_base_url(), key)?;
        }
        let data = merge::initial(a.data.clone(), &b.data);
        // 可重入的迁移。进程中断后补齐缺失项，绝不重放旧文件覆盖已提交数据。
        for (name, value) in [(SEQUENCE, data), (HISTORY, json!(history)), (PREFS, prefs)] {
            let path = db.root.join(name);
            if !path.try_exists().map_err(|e| e.to_string())? {
                write_json(&path, &value)?;
            }
        }
        db.read_sequence()?;
        db.history()?;
        db.refresh(&mut settings)?;
        write_json(&marker, &json!({"version":1,"notice":db.notice}))?;
        Ok(db)
    }
}
