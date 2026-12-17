//! Everything the actions show on the deck or send to a property inspector
//! goes through `Ui`, addressed by instance id. The real implementation
//! looks the `openaction::Instance` up; tests use a recording fake, so the
//! action logic runs under test without a live OpenDeck.

use crate::actions::Control;
use crate::controller::Controller;
use crate::render::dnd::{self, DndView};
use crate::render::layout::{self, LayoutView};
use crate::render::level::{self, LevelView};
use crate::render::media::{self, NowPlayingView};
use crate::render::power::PowerFrame;
use crate::render::profile::{self, ProfileView};
use async_trait::async_trait;
use dashmap::DashMap;
use openaction::{Instance, OpenActionResult};
use serde_json::Value;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

#[async_trait]
pub trait Ui: Send + Sync {
    async fn show_level(&self, control: &Control, view: &LevelView);
    async fn show_profile(&self, control: &Control, view: &ProfileView);
    /// A key only (the action has no dial layout).
    async fn show_dnd(&self, control: &Control, view: &DndView);
    /// A key only (the action has no dial layout).
    async fn show_layout(&self, control: &Control, view: &LayoutView);
    /// A dial only (the action has no key tile).
    async fn show_media(&self, control: &Control, view: &NowPlayingView);
    /// Power Profile frames are drawn by the action (`crate::power::format`),
    /// so this only sends them.
    async fn show_power(&self, control: &Control, frame: &PowerFrame);
    async fn alert(&self, id: &str);
    async fn send_to_pi(&self, id: &str, payload: Value);
    /// The instance (re)appeared or disappeared: its next frame must be sent
    /// even if it matches the last one.
    fn forget(&self, id: &str);
}

/// What one instance is shown: a key image or a touch-strip payload.
enum Frame {
    Image(String),
    /// A key image with a native title painted over it.
    Titled(String, String),
    Feedback(Value),
}

impl Frame {
    fn digest(&self) -> u64 {
        let mut h = DefaultHasher::new();
        match self {
            Frame::Image(s) => s.hash(&mut h),
            Frame::Titled(image, title) => (image, title).hash(&mut h),
            Frame::Feedback(v) => v.to_string().hash(&mut h),
        }
        h.finish()
    }
}

/// Sends through openaction, skipping a frame identical to the one the
/// instance already shows (a re-render after an unrelated change is free).
#[derive(Default)]
pub struct OpenDeckUi {
    last: DashMap<String, u64>,
}

impl OpenDeckUi {
    async fn show(&self, control: &Control, frame: Frame) {
        let digest = frame.digest();
        let Some(first) = self.is_new(&control.id, digest) else {
            return;
        };
        let Some(instance) = openaction::get_instance(control.id.clone()).await else {
            return;
        };
        let result = send(&instance, frame, first).await;
        self.record(&control.id, digest, result);
    }

    /// `None` when `id` already shows the frame with `digest`; otherwise
    /// whether it is the instance's first frame since it (re)appeared.
    fn is_new(&self, id: &str, digest: u64) -> Option<bool> {
        match self.last.get(id) {
            Some(d) if *d == digest => None,
            Some(_) => Some(false),
            None => Some(true),
        }
    }

    /// Remembers a frame that was sent. After a failure nothing is
    /// remembered, so the next frame is sent whatever it is.
    fn record(&self, id: &str, digest: u64, result: Result<(), impl std::fmt::Display>) {
        match result {
            Ok(()) => {
                self.last.insert(id.to_string(), digest);
            }
            Err(e) => {
                log::warn!("render failed for {id}: {e}");
                self.last.remove(id);
            }
        }
    }
}

async fn send(instance: &Instance, frame: Frame, first: bool) -> OpenActionResult<()> {
    match frame {
        Frame::Image(image) => send_image(instance, image, first).await,
        Frame::Titled(image, title) => send_titled(instance, image, title).await,
        Frame::Feedback(payload) => instance.set_feedback(&payload).await,
    }
}

/// A key image with its text baked in: the native title is cleared once
/// per appearance so OpenDeck doesn't paint a second copy.
async fn send_image(instance: &Instance, image: String, first: bool) -> OpenActionResult<()> {
    if first && let Err(e) = instance.set_title(Some(String::new()), None).await {
        log::warn!("set_title failed: {e}");
    }
    instance.set_image(Some(image), None).await
}

/// A key image with the native title OpenDeck paints over it; the title is
/// not attempted once the image failed.
async fn send_titled(instance: &Instance, image: String, title: String) -> OpenActionResult<()> {
    instance.set_image(Some(image), None).await?;
    instance.set_title(Some(title), None).await
}

#[async_trait]
impl Ui for OpenDeckUi {
    async fn show_level(&self, control: &Control, view: &LevelView) {
        let frame = match control.controller {
            Controller::Keypad => Frame::Image(level::tile_image(view)),
            Controller::Encoder => Frame::Feedback(level::strip_feedback(view)),
        };
        self.show(control, frame).await;
    }

    async fn show_profile(&self, control: &Control, view: &ProfileView) {
        let frame = match control.controller {
            Controller::Keypad => Frame::Image(profile::tile_image(view)),
            Controller::Encoder => Frame::Feedback(profile::strip_feedback(view)),
        };
        self.show(control, frame).await;
    }

    async fn show_dnd(&self, control: &Control, view: &DndView) {
        self.show(control, Frame::Image(dnd::tile_image(view)))
            .await;
    }

    async fn show_layout(&self, control: &Control, view: &LayoutView) {
        self.show(control, Frame::Image(layout::tile_image(view)))
            .await;
    }

    async fn show_media(&self, control: &Control, view: &NowPlayingView) {
        self.show(control, Frame::Feedback(media::strip_feedback(view)))
            .await;
    }

    async fn show_power(&self, control: &Control, frame: &PowerFrame) {
        let frame = match frame.clone() {
            PowerFrame::Key { image, title } => Frame::Titled(image, title),
            PowerFrame::Strip(payload) => Frame::Feedback(payload),
        };
        self.show(control, frame).await;
    }

    async fn alert(&self, id: &str) {
        if let Some(instance) = openaction::get_instance(id.to_string()).await
            && let Err(e) = instance.show_alert().await
        {
            log::warn!("show_alert failed for {id}: {e}");
        }
    }

    async fn send_to_pi(&self, id: &str, payload: Value) {
        if let Some(instance) = openaction::get_instance(id.to_string()).await
            && let Err(e) = instance.send_to_property_inspector(payload).await
        {
            log::warn!("send_to_property_inspector failed for {id}: {e}");
        }
    }

    fn forget(&self, id: &str) {
        self.last.remove(id);
    }
}

#[cfg(test)]
pub mod fake {
    use super::*;
    use std::sync::Mutex;

    /// Records what would have been shown, one readable line per call.
    #[derive(Default)]
    pub struct FakeUi {
        events: Mutex<Vec<String>>,
    }

    impl FakeUi {
        pub fn events(&self) -> Vec<String> {
            self.events.lock().unwrap().clone()
        }

        pub fn alerts(&self) -> usize {
            self.events()
                .iter()
                .filter(|e| e.starts_with("alert "))
                .count()
        }

        pub fn clear(&self) {
            self.events.lock().unwrap().clear();
        }

        fn push(&self, e: String) {
            self.events.lock().unwrap().push(e);
        }
    }

    #[async_trait]
    impl Ui for FakeUi {
        async fn show_level(&self, control: &Control, view: &LevelView) {
            self.push(format!("level {} {}", control.id, view.value_text));
        }
        async fn show_profile(&self, control: &Control, view: &ProfileView) {
            self.push(format!(
                "profile {} {} {}",
                control.id, view.shown, view.hint
            ));
        }
        async fn show_dnd(&self, control: &Control, view: &DndView) {
            self.push(format!("dnd {} {} {}", control.id, view.state, view.hint));
        }
        async fn show_layout(&self, control: &Control, view: &LayoutView) {
            self.push(format!(
                "layout {} {} {}",
                control.id, view.title, view.hint
            ));
        }
        async fn show_media(&self, control: &Control, view: &NowPlayingView) {
            self.push(format!(
                "media {} {} {} {}%",
                control.id, view.title, view.artist, view.progress
            ));
        }
        async fn show_power(&self, control: &Control, frame: &PowerFrame) {
            self.push(match frame {
                PowerFrame::Key { title, .. } => format!("power {} key {title}", control.id),
                PowerFrame::Strip(payload) => format!("power {} strip {payload}", control.id),
            });
        }
        async fn alert(&self, id: &str) {
            self.push(format!("alert {id}"));
        }
        async fn send_to_pi(&self, id: &str, payload: Value) {
            self.push(format!(
                "pi {id} {}",
                payload["event"].as_str().unwrap_or("")
            ));
        }
        fn forget(&self, _id: &str) {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identical_frames_have_identical_digests() {
        let a = Frame::Feedback(serde_json::json!({"value": "45%"}));
        let b = Frame::Feedback(serde_json::json!({"value": "45%"}));
        let c = Frame::Feedback(serde_json::json!({"value": "50%"}));
        assert_eq!(a.digest(), b.digest());
        assert_ne!(a.digest(), c.digest());
    }

    #[test]
    fn a_titled_key_frame_changes_with_its_title() {
        let a = Frame::Titled("img".into(), "Balanced".into());
        let b = Frame::Titled("img".into(), "Performance".into());
        assert_ne!(a.digest(), b.digest());
        assert_eq!(
            a.digest(),
            Frame::Titled("img".into(), "Balanced".into()).digest()
        );
    }

    #[test]
    fn a_frame_is_new_unless_the_instance_already_shows_it() {
        let ui = OpenDeckUi::default();
        assert_eq!(ui.is_new("k", 1), Some(true), "first frame");
        ui.record("k", 1, Ok::<(), String>(()));
        assert_eq!(ui.is_new("k", 1), None, "same frame again");
        assert_eq!(ui.is_new("k", 2), Some(false), "a different frame");
        assert_eq!(ui.is_new("other", 1), Some(true), "per instance");
    }

    #[test]
    fn a_failed_send_is_retried_whatever_the_next_frame() {
        let ui = OpenDeckUi::default();
        ui.record("k", 1, Ok::<(), String>(()));
        ui.record("k", 2, Err("socket closed"));
        assert_eq!(ui.is_new("k", 1), Some(true));
        assert_eq!(ui.is_new("k", 2), Some(true));
    }

    /// Without a live OpenDeck no instance is found: nothing counts as
    /// shown, so each frame is sent once the instance exists; alerts and
    /// page messages are dropped.
    #[tokio::test]
    async fn frames_for_an_instance_opendeck_does_not_know_are_not_recorded() {
        let ui = OpenDeckUi::default();
        let (key, dial) = (Control::key("k"), Control::dial("d"));
        let level = crate::brightness::brightness_view(Some(50));
        let profile = crate::profile::key_view(Some("Default"), "gaming");
        for c in [&key, &dial] {
            ui.show_level(c, &level).await;
            ui.show_profile(c, &profile).await;
        }
        let dnd = crate::dnd::view(crate::dnd::Inhibition::Off, false);
        ui.show_dnd(&key, &dnd).await;
        let layout = crate::layout::view(&crate::layout::LayoutSettings::default(), true);
        ui.show_layout(&key, &layout).await;
        let media = crate::media::view(&crate::media::Players::Unknown, None);
        ui.show_media(&dial, &media).await;
        for c in [&key, &dial] {
            ui.show_power(c, &crate::render::power::linux_only(c.controller))
                .await;
        }
        ui.alert("k").await;
        ui.send_to_pi("k", serde_json::json!({ "event": "x" }))
            .await;
        assert!(ui.last.is_empty());
    }

    #[test]
    fn a_forgotten_instance_gets_its_next_frame_as_a_first_one() {
        let ui = OpenDeckUi::default();
        ui.record("k", 1, Ok::<(), String>(()));
        ui.forget("k");
        assert_eq!(ui.is_new("k", 1), Some(true));
    }
}
