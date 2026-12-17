//! Pure renderers: view models in, touch-strip payloads and key-image SVG
//! data URIs out. `render` owns every view-model type (`LevelView`,
//! `ProfileView`), so dependencies always point feature -> render. Sending
//! frames to the deck is `crate::ui`'s job.

pub mod dnd;
pub mod icons;
pub mod layout;
pub mod level;
pub mod media;
pub mod power;
pub mod profile;
pub mod text;
pub mod tile;

/// Every key of a touch-strip payload names an item of the shipped layout
/// (`assets/layouts/*.json`, passed as its text).
#[cfg(test)]
pub fn assert_keys_in_layout(feedback: &serde_json::Value, layout: &str) {
    let layout: serde_json::Value = serde_json::from_str(layout).unwrap();
    let keys: Vec<&str> = layout["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["key"].as_str().unwrap())
        .collect();
    for k in feedback.as_object().unwrap().keys() {
        assert!(keys.contains(&k.as_str()), "layout has no item keyed {k}");
    }
}
