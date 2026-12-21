use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProducerSettings {
    pub schema_version: u8,
    pub producer_namespace: String,
    pub display_name: String,
    pub description: String,
    pub timezone: String,
    pub destinations: Vec<Destination>,
    pub creative_defaults: CreativeDefaults,
    pub release_policy: ReleasePolicy,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Destination {
    pub platform: String,
    pub account_ref: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreativeDefaults {
    pub caption_style: String,
    pub personality: String,
    pub colors: Vec<String>,
    pub motion_intensity: u8,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReleasePolicy {
    pub mode: String,
    pub requires_explicit_approval: bool,
    pub future_scheduling_enabled: bool,
    pub posts_per_day: u8,
    pub slots: Vec<String>,
}
impl ProducerSettings {
    pub fn validate(&self) -> Result<(), String> {
        let p = &self.release_policy;
        let c = &self.creative_defaults;
        if self.schema_version != 1
            || self.producer_namespace.trim().is_empty()
            || self.producer_namespace.len() > 80
            || self.display_name.trim().is_empty()
            || self.display_name.chars().count() > 120
            || self.description.len() > 4000
            || self.timezone.is_empty()
            || self.timezone.len() > 100
            || self.destinations.len() > 20
            || !matches!(c.caption_style.as_str(), "word_box" | "clean")
            || c.personality.len() > 120
            || c.motion_intensity > 100
            || c.colors.len() > 8
            || !matches!(p.mode.as_str(), "prepare_only" | "manual_approval")
            || !p.requires_explicit_approval
            || !(1..=12).contains(&p.posts_per_day)
            || p.slots.len() != p.posts_per_day as usize
        {
            return Err("Invalid producer settings or release policy".into());
        }
        if c.colors.iter().any(|v| {
            v.len() != 7 || !v.starts_with('#') || !v[1..].bytes().all(|b| b.is_ascii_hexdigit())
        }) || self.destinations.iter().any(|d| {
            !matches!(d.platform.as_str(), "youtube" | "instagram" | "tiktok")
                || d.account_ref.len() > 255
                || !d.account_ref.starts_with(&format!("{}:", d.platform))
        }) || p.slots.iter().any(|s| {
            s.len() != 5
                || !s.is_ascii()
                || !s
                    .bytes()
                    .enumerate()
                    .all(|(i, b)| i == 2 || b.is_ascii_digit())
                || s.as_bytes()[2] != b':'
                || s[..2].parse::<u8>().map_or(true, |h| h > 23)
                || s[3..].parse::<u8>().map_or(true, |m| m > 59)
        }) {
            return Err("Invalid producer colors, destinations or time slots".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn imported_settings_preserve_restrictions_and_reject_secrets() {
        let example = serde_json::json!({"schema_version":1,"producer_namespace":"example","display_name":"Example Studio","description":"","timezone":"UTC","destinations":[],"creative_defaults":{"caption_style":"word_box","personality":"project_directed","colors":["#ffffff"],"motion_intensity":60},"release_policy":{"mode":"prepare_only","requires_explicit_approval":true,"future_scheduling_enabled":false,"posts_per_day":2,"slots":["12:00","19:00"]}});
        let settings: ProducerSettings = serde_json::from_value(example.clone()).unwrap();
        assert!(settings.validate().is_ok());
        let mut invalid = settings.clone();
        invalid.producer_namespace = " ".into();
        assert!(invalid.validate().is_err());
        invalid = settings.clone();
        invalid.release_policy.slots[0] = "é:00".into();
        assert!(invalid.validate().is_err());
        invalid = settings.clone();
        invalid.release_policy.requires_explicit_approval = false;
        assert!(invalid.validate().is_err());
        invalid = settings.clone();
        invalid.creative_defaults.motion_intensity = 101;
        assert!(invalid.validate().is_err());
        let mut invalid = example;
        invalid["access_token"] = serde_json::json!("fixture");
        assert!(serde_json::from_value::<ProducerSettings>(invalid).is_err());
    }
}
