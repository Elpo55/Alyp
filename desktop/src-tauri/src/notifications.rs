use alyp_engine::i18n::Locale;
use parking_lot::Mutex;
use serde_json::Value;
use std::collections::VecDeque;

#[derive(Default)]
pub struct Notifications {
    seen: Mutex<VecDeque<String>>,
    language: Locale,
}

struct Goal {
    title: &'static str,
    #[cfg(target_os = "macos")]
    id: String,
    body: String,
}

impl Notifications {
    pub fn new(language: Locale) -> Self {
        Self {
            language,
            ..Default::default()
        }
    }
    fn pending(status: &Value) -> &[Value] {
        if status["notify_goals"] == true
            && let Some(goals) = status["goals"].as_array()
        {
            return goals;
        }
        &[]
    }

    fn new_goals(&self, goals: &[Value]) -> Vec<Goal> {
        if goals.is_empty() {
            return Vec::new();
        }
        let mut seen = self.seen.lock();
        let language = self.language.get();
        goals
            .iter()
            .filter_map(|goal| {
                let id = goal["id"].as_str()?;
                if id.is_empty() || seen.iter().any(|key| key == id) {
                    return None;
                }
                let name = goal["brawler"].as_str().unwrap_or_default();
                let metric = goal["metric"].as_str()?;
                let target = goal["target"].as_u64()?;
                if seen.len() == 256 {
                    seen.pop_front();
                }
                seen.push_back(id.to_owned());
                Some(Goal {
                    #[cfg(target_os = "macos")]
                    id: id.to_owned(),
                    title: language.text("Goal reached"),
                    body: language.goal(name, metric, target),
                })
            })
            .collect()
    }

    pub fn show(&self, status: &Value) {
        self.deliver(Self::pending(status));
    }

    pub fn show_goal(&self, goal: &Value) {
        self.deliver(std::slice::from_ref(goal));
    }

    fn deliver(&self, goals: &[Value]) {
        for goal in self.new_goals(goals) {
            tauri::async_runtime::spawn_blocking(move || {
                let _ = send(goal);
            });
        }
    }
}

#[cfg(windows)]
fn send(goal: Goal) -> anyhow::Result<()> {
    use tauri_winrt_notification::Toast;
    use windows_registry::CURRENT_USER;

    const APP: &str = "com.alyp.desktop";
    let key = CURRENT_USER.create(format!(r"Software\Classes\AppUserModelId\{APP}"))?;
    if key.get_string("DisplayName").as_deref().ok() != Some("Alyp") {
        key.set_string("DisplayName", "Alyp")?;
    }
    Toast::new(APP).title(goal.title).text1(&goal.body).show()?;
    Ok(())
}

#[cfg(target_os = "macos")]
fn send(goal: Goal) -> anyhow::Result<()> {
    use block2::RcBlock;
    use objc2::runtime::Bool;
    use objc2_foundation::{NSBundle, NSError, NSString};
    use objc2_user_notifications::{
        UNAuthorizationOptions, UNMutableNotificationContent, UNNotificationRequest,
        UNUserNotificationCenter,
    };

    if NSBundle::mainBundle().bundleIdentifier().is_none() {
        return Ok(());
    }
    let complete = RcBlock::new(move |granted: Bool, _: *mut NSError| {
        if !granted.as_bool() {
            return;
        }
        let content = UNMutableNotificationContent::new();
        content.setTitle(&NSString::from_str(goal.title));
        content.setBody(&NSString::from_str(&goal.body));
        let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
            &NSString::from_str(&goal.id),
            &content,
            None,
        );
        UNUserNotificationCenter::currentNotificationCenter()
            .addNotificationRequest_withCompletionHandler(&request, None);
    });
    UNUserNotificationCenter::currentNotificationCenter()
        .requestAuthorizationWithOptions_completionHandler(
            UNAuthorizationOptions::Alert,
            &complete,
        );
    Ok(())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn send(goal: Goal) -> anyhow::Result<()> {
    notify_rust::Notification::new()
        .summary(goal.title)
        .body(&goal.body)
        .appname("Alyp")
        .show()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn new_goals_use_the_selected_language_without_replaying_old_goals() {
        let language = Locale::default();
        let queue = Notifications::new(language.clone());
        let mut goal = json!({"id":"first","brawler":"CROW","target":1,"metric":"wins"});
        assert_eq!(
            queue.new_goals(std::slice::from_ref(&goal))[0].title,
            "Goal reached"
        );
        language.set(alyp_engine::i18n::Language::from_code("fr").unwrap());
        assert!(queue.new_goals(std::slice::from_ref(&goal)).is_empty());
        goal["id"] = "second".into();
        let goals = queue.new_goals(&[goal]);
        assert_eq!(goals[0].title, "Objectif atteint");
        assert_eq!(goals[0].body, "Corbac (1 victoire)");
    }

    #[test]
    fn only_announces_each_goal_once_after_opt_in() {
        let queue = Notifications::default();
        let mut status = json!({
            "notify_goals": false,
            "goals": [{"id":"a","brawler":"Bull","target":1000,"metric":"trophies"}]
        });
        assert!(Notifications::pending(&status).is_empty());
        status["notify_goals"] = true.into();
        let goals = queue.new_goals(std::slice::from_ref(&status["goals"][0]));
        assert_eq!(goals.len(), 1);
        assert_eq!(goals[0].body, "Bull reached 1000 trophies");
        assert!(queue.new_goals(Notifications::pending(&status)).is_empty());
        status["goals"].as_array_mut().unwrap().push(json!({
            "id":"b","brawler":"Piper","target":3,"metric":"wins"
        }));
        let recovered = queue.new_goals(Notifications::pending(&status));
        assert_eq!(recovered.len(), 1);
        assert_eq!(recovered[0].body, "Piper won 3 matches");
        assert!(
            queue
                .new_goals(std::slice::from_ref(&status["goals"][1]))
                .is_empty()
        );
    }
}
