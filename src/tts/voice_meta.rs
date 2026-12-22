//! 保守推断声音元数据。这些信息只用于描述声音，不能据此判断能否合成。
use super::VoiceSpec;
pub const LANGUAGES: &[(&str, &str)] = &[
    ("Chinese (Mandarin)", "zh"),
    ("Cantonese", "yue"),
    ("English", "en"),
    ("Japanese", "ja"),
    ("Korean", "ko"),
    ("Spanish", "es"),
    ("Portuguese", "pt"),
    ("Russian", "ru"),
    ("French", "fr"),
    ("German", "de"),
    ("Italian", "it"),
    ("Arabic", "ar"),
    ("Turkish", "tr"),
    ("Dutch", "nl"),
    ("Ukrainian", "uk"),
    ("Vietnamese", "vi"),
    ("Indonesian", "id"),
    ("Thai", "th"),
    ("Polish", "pl"),
    ("Romanian", "ro"),
    ("Greek", "el"),
    ("Czech", "cs"),
    ("Finnish", "fi"),
    ("Hindi", "hi"),
];
fn words(text: &str) -> Vec<String> {
    let mut spaced = String::new();
    let mut previous = ' ';
    for ch in text.chars().take(2400) {
        if ch.is_uppercase() && previous.is_lowercase() {
            spaced.push(' ');
        }
        spaced.push(if ch.is_alphabetic() { ch } else { ' ' });
        previous = ch;
    }
    spaced.split_whitespace().map(str::to_lowercase).collect()
}
pub fn infer(
    key: &str,
    display: &str,
    description: Option<&str>,
) -> (Option<String>, Option<String>) {
    let lower: String = key.chars().take(200).collect::<String>().to_lowercase();
    let mut language = LANGUAGES.iter().find_map(|(prefix, code)| {
        lower
            .strip_prefix(&prefix.to_lowercase())
            .filter(|tail| tail.starts_with('_'))
            .map(|_| *code)
    });
    if language.is_none()
        && ["male-qn-", "female-", "presenter_", "audiobook_"]
            .iter()
            .any(|p| lower.starts_with(p))
    {
        language = Some("zh");
    }
    // Public System Voice ID List (2026-12-03): the two unprefixed Mandarin rows.
    if language.is_none() && ["arrogant_miss", "robot_armor"].contains(&lower.as_str()) {
        language = Some("zh");
    }
    // Legacy aliases retained by TaleShelf's MiniMax fallback catalog. These are
    // separate from the 332-ID public fixture and use their own language mapping.
    if language.is_none()
        && [
            "calm_woman",
            "wise_woman",
            "deep_voice_man",
            "lively_girl",
            "friendly_person",
            "casual_guy",
        ]
        .contains(&lower.as_str())
    {
        language = Some("zh");
    }
    if language.is_none() {
        let description = description.unwrap_or_default();
        let tokens = words(description);
        if tokens
            .iter()
            .any(|word| ["chinese", "mandarin"].contains(&word.as_str()))
        {
            language = Some("zh");
        }
        let mut matches = LANGUAGES
            .iter()
            .filter_map(|(label, code)| {
                tokens
                    .iter()
                    .any(|word| word == &label.to_lowercase())
                    .then_some(*code)
            })
            .collect::<Vec<_>>();
        for (label, code) in [
            ("中文", "zh"),
            ("普通话", "zh"),
            ("英文", "en"),
            ("英语", "en"),
            ("粤语", "yue"),
            ("日语", "ja"),
            ("韩语", "ko"),
        ] {
            if description
                .chars()
                .take(2000)
                .collect::<String>()
                .contains(label)
            {
                matches.push(code);
            }
        }
        matches.sort_unstable();
        matches.dedup();
        if let Some(code) = language {
            matches.push(code);
            matches.sort_unstable();
            matches.dedup();
        }
        language = None;
        if matches.len() == 1 {
            language = Some(matches[0]);
        }
    }
    let tokens = words(&format!(
        "{} {}",
        key.chars().take(200).collect::<String>(),
        display.chars().take(200).collect::<String>()
    ));
    let female = tokens
        .iter()
        .any(|s| ["female", "woman", "women", "girl", "lady", "queen"].contains(&s.as_str()));
    let male = tokens
        .iter()
        .any(|s| ["male", "man", "guy", "boy", "gentleman"].contains(&s.as_str()));
    let gender = match (female, male) {
        (true, false) => Some("female"),
        (false, true) => Some("male"),
        _ => None,
    };
    (language.map(String::from), gender.map(String::from))
}
pub fn fill(voice: &mut VoiceSpec) {
    let (language, gender) = infer(
        &voice.voice_key,
        &voice.display_name,
        voice.description.as_deref(),
    );
    if voice.language.is_none() {
        voice.language = language;
    }
    if voice.gender.is_none() {
        voice.gender = gender;
    }
}
/// 缺失的来源标签按 SQL 筛选维度的相同规则规范化。非空值保留原始拼写，包括带地区的语言标签。
pub fn display_value(value: Option<&str>) -> Option<&str> {
    value
        .map(str::trim)
        .filter(|v| !v.is_empty() && !v.eq_ignore_ascii_case("unknown"))
}
/// 只处理已有内置记录，保留已提供的元数据和覆盖设置。
pub async fn backfill(pool: &sqlx::SqlitePool) -> Result<u64, sqlx::Error> {
    use sqlx::Row;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let rows = sqlx::query("SELECT id,voice_key,display_name,description FROM tts_voices WHERE kind='builtin' AND (language IS NULL OR gender IS NULL)").fetch_all(&mut *tx).await?;
    let mut changed = 0;
    for row in rows {
        let (language, gender) = infer(
            row.get("voice_key"),
            row.get("display_name"),
            row.get("description"),
        );
        changed += sqlx::query("UPDATE tts_voices SET language=coalesce(language,?),gender=coalesce(gender,?) WHERE id=? AND ((language IS NULL AND ? IS NOT NULL) OR (gender IS NULL AND ? IS NOT NULL))").bind(&language).bind(&gender).bind(row.get::<&str,_>("id")).bind(&language).bind(&gender).execute(&mut *tx).await?.rows_affected();
    }
    tx.commit().await?;
    if changed > 0 {
        eprintln!("Backfilled metadata for {changed} builtin voices");
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_hints() {
        for (prefix, code) in LANGUAGES {
            assert_eq!(
                infer(&format!("{}_Example", prefix.to_uppercase()), "", None)
                    .0
                    .as_deref(),
                Some(*code)
            );
        }
        for (id, lang, gender) in [
            ("Korean_AirheadedGirl", Some("ko"), Some("female")),
            ("finnish_female_4_v1", Some("fi"), Some("female")),
            ("English_CalmWoman", Some("en"), Some("female")),
            ("English_ReservedYoungMan", Some("en"), Some("male")),
            ("English_Manager", Some("en"), None),
            ("Human", None, None),
            ("female-shaonv", Some("zh"), Some("female")),
            ("male-qn-qingse", Some("zh"), Some("male")),
            ("presenter_test", Some("zh"), None),
            ("audiobook_test", Some("zh"), None),
            ("Calm_Woman", Some("zh"), Some("female")),
            ("Arrogant_Miss", Some("zh"), None),
            ("Robot_Armor", Some("zh"), None),
            ("Englishish_Girl", None, Some("female")),
            ("unknown", None, None),
        ] {
            let got = infer(id, "", None);
            assert_eq!((got.0.as_deref(), got.1.as_deref()), (lang, gender), "{id}");
        }
        assert_eq!(
            infer("unknown", "", Some("中文，合成测试描述"))
                .0
                .as_deref(),
            Some("zh")
        );
        assert_eq!(infer("unknown", "", Some("English and Korean")).0, None);
        assert_eq!(infer("unknown", "Female Male", None).1, None);
    }
    #[test]
    fn public_catalog_fixture() {
        let rows: serde_json::Value = serde_json::from_str(include_str!(
            "../../tests/fixtures/minimax-system-voices.json"
        ))
        .unwrap();
        let rows = rows["voices"].as_array().unwrap();
        assert_eq!(rows.len(), 332);
        let mut ids = std::collections::HashSet::new();
        let mut languages = std::collections::HashSet::new();
        for row in rows {
            let id = row["id"].as_str().unwrap();
            assert!(ids.insert(id));
            let code = row["language"].as_str().unwrap();
            languages.insert(code);
            assert_eq!(infer(id, "", None).0.as_deref(), Some(code), "{id}");
        }
        assert_eq!(languages.len(), 24);
        for id in [
            "Korean_AirheadedGirl",
            "finnish_female_4_v1",
            "Chinese (Mandarin)_BashfulGirl",
            "English_Aussie_Bloke",
        ] {
            assert!(ids.contains(id));
        }
    }
}
