//! The Power Profile action, on a dial or a key: steps the system power
//! profile (power-profiles-daemon or tuned-ppd, on the system bus) and
//! shows it. `crate::power` holds the logic and the D-Bus side; this is the
//! adapter between it, OpenDeck's events and `crate::ui::Ui`.
//!
//! Power profiles are Linux only. Elsewhere the action is still registered
//! (the manifest is shared) and its controls say "Linux only".

use super::Control;
use crate::render::power::{self as frames};
use crate::ui::Ui;
use async_trait::async_trait;
use openaction::{Action, Instance, OpenActionResult};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[cfg(target_os = "linux")]
pub use linux::PowerProfileAction;
#[cfg(not(target_os = "linux"))]
pub use unsupported::UnsupportedPowerProfile as PowerProfileAction;

pub const UUID: &str = "com.jfms7s.utilities.power-profile";

/// The action has nothing to configure per instance. Still a struct rather
/// than `()`: OpenDeck sends `"settings": {}` with every event, and a map
/// can't deserialize into `()` (openaction would log an ERROR each time).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PowerProfileSettings {}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use crate::actions::Instances;
    use crate::power::decision::{
        Available, Conditions, ProfileState, Request, Snapshot, request_on_release,
    };
    use crate::power::format::{frame_for, status_frame};
    use crate::power::hub::{ProfileHub, Renderer, RequestError};
    use crate::power::telemetry::{Telemetry, TelemetrySink};
    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::time::Instant;
    use tokio::sync::mpsc;

    /// Draws every hub change, and every new temperature reading, on the
    /// visible instances through `Ui`.
    pub struct UiRenderer {
        ui: Arc<dyn Ui>,
        instances: Arc<Instances<()>>,
        telemetry: Arc<Telemetry>,
        /// The snapshot last rendered. Held across the draws so a
        /// temperature update and a state render never interleave: an
        /// update drawn between a render's reads and its writes could put
        /// the temperature over a "Held by" line that just arrived.
        shown: tokio::sync::Mutex<Snapshot>,
    }

    impl UiRenderer {
        pub fn new(
            ui: Arc<dyn Ui>,
            instances: Arc<Instances<()>>,
            telemetry: Arc<Telemetry>,
        ) -> Self {
            Self {
                ui,
                instances,
                telemetry,
                // The hub's own starting view; it renders every change from it.
                shown: tokio::sync::Mutex::new(Snapshot {
                    state: ProfileState::Unavailable,
                    conditions: Conditions::default(),
                    available: Available::ALL,
                }),
            }
        }
    }

    #[async_trait]
    impl Renderer for UiRenderer {
        async fn render(&self, snapshot: &Snapshot) {
            let mut shown = self.shown.lock().await;
            *shown = snapshot.clone();
            let telemetry = self.telemetry.latest();
            for (control, ()) in self.instances.snapshot() {
                let frame = frame_for(control.controller, snapshot, telemetry.as_deref());
                self.ui.show_power(&control, &frame).await;
            }
        }
    }

    #[async_trait]
    impl TelemetrySink for UiRenderer {
        /// Redraws the dials' status line only; keys show no temperature.
        async fn telemetry_changed(&self) {
            let shown = self.shown.lock().await;
            let telemetry = self.telemetry.latest();
            for (control, ()) in self.instances.snapshot() {
                if let Some(frame) = status_frame(control.controller, &shown, telemetry.as_deref())
                {
                    self.ui.show_power(&control, &frame).await;
                }
            }
        }
    }

    struct Shared {
        hub: ProfileHub,
        ui: Arc<dyn Ui>,
        instances: Arc<Instances<()>>,
        telemetry: Arc<Telemetry>,
        /// When each key instance went down, to tell a press from a long
        /// press on release.
        key_downs: Mutex<HashMap<String, Instant>>,
        /// Gestures waiting for the request worker, in the order they came.
        requests: mpsc::UnboundedSender<(Control, Request)>,
    }

    /// Translates OpenDeck events into hub calls.
    #[derive(Clone)]
    pub struct PowerProfileAction {
        shared: Arc<Shared>,
    }

    impl PowerProfileAction {
        /// Builds the action and starts the system-bus hub, the cooling
        /// sync, the temperature poller and the request worker.
        pub fn start(ui: Arc<dyn Ui>) -> Self {
            let instances = Arc::new(Instances::new());
            let telemetry = Arc::new(Telemetry::default());
            let renderer = Arc::new(UiRenderer::new(
                ui.clone(),
                instances.clone(),
                telemetry.clone(),
            ));
            let hub = crate::power::start(renderer, instances.clone(), telemetry.clone());
            Self::new(hub, ui, instances, telemetry)
        }

        pub(crate) fn new(
            hub: ProfileHub,
            ui: Arc<dyn Ui>,
            instances: Arc<Instances<()>>,
            telemetry: Arc<Telemetry>,
        ) -> Self {
            let (requests, queue) = mpsc::unbounded_channel();
            tokio::spawn(run_requests(hub.clone(), ui.clone(), queue));
            Self {
                shared: Arc::new(Shared {
                    hub,
                    ui,
                    instances,
                    telemetry,
                    key_downs: Mutex::new(HashMap::new()),
                    requests,
                }),
            }
        }

        fn key_downs(&self) -> std::sync::MutexGuard<'_, HashMap<String, Instant>> {
            self.shared
                .key_downs
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
        }

        /// Starts showing `control`: tracks it, then draws what the hub shows.
        pub async fn appear(&self, control: &Control) {
            self.shared.ui.forget(&control.id);
            // Track first: a change from here on is rendered to it as well.
            self.shared.instances.insert(control, &());
            let telemetry = self.shared.telemetry.latest();
            let frame = frame_for(
                control.controller,
                &self.shared.hub.snapshot(),
                telemetry.as_deref(),
            );
            self.shared.ui.show_power(control, &frame).await;
        }

        /// Stops showing an instance, forgetting any key-down it had.
        pub fn disappear(&self, id: &str) {
            self.shared.instances.remove(id);
            self.key_downs().remove(id);
        }

        /// Records that a key went down at `at`.
        pub fn pressed(&self, id: &str, at: Instant) {
            self.key_downs().insert(id.to_string(), at);
        }

        /// A key released at `at`: a press cycles to the next profile, a
        /// long press resets to Balanced. A release without a recorded
        /// key-down counts as a press.
        pub fn released(&self, control: &Control, at: Instant) {
            let held = self
                .key_downs()
                .remove(&control.id)
                .map(|down| at.saturating_duration_since(down));
            self.request(control, request_on_release(held));
        }

        /// Queues `request` for the worker. Never waits: the D-Bus call
        /// must not hold up the event loop every action shares.
        pub fn request(&self, control: &Control, request: Request) {
            // The worker lives as long as the hub; a send can only fail
            // while the runtime shuts down.
            let _ = self.shared.requests.send((control.clone(), request));
        }
    }

    /// Runs the queued gestures one at a time, in order, so requests never
    /// overlap (the hub's in-flight bookkeeping relies on it) and the next
    /// rotation steps from what the previous one asked for.
    async fn run_requests(
        hub: ProfileHub,
        ui: Arc<dyn Ui>,
        mut queue: mpsc::UnboundedReceiver<(Control, Request)>,
    ) {
        while let Some((control, request)) = queue.recv().await {
            handle(&hub, &*ui, &control, request).await;
        }
    }

    /// Asks the hub for `request`; a refused or failed one alerts `control`.
    async fn handle(hub: &ProfileHub, ui: &dyn Ui, control: &Control, request: Request) {
        if let Err(e) = hub.request(request).await {
            // A dimmed dial is refused on every detent; the alert is the
            // feedback, so don't also fill the log with it.
            match e {
                RequestError::NotConnected => log::debug!("{request:?} refused: {e}"),
                RequestError::Dbus(_) => log::warn!("{request:?} failed: {e}"),
            }
            ui.alert(&control.id).await;
        }
    }

    #[async_trait]
    impl Action for PowerProfileAction {
        const UUID: &'static str = UUID;
        type Settings = PowerProfileSettings;

        async fn will_appear(
            &self,
            instance: &Instance,
            _: &PowerProfileSettings,
        ) -> OpenActionResult<()> {
            self.appear(&Control::of(instance)).await;
            Ok(())
        }

        async fn will_disappear(
            &self,
            instance: &Instance,
            _: &PowerProfileSettings,
        ) -> OpenActionResult<()> {
            self.disappear(&instance.instance_id);
            Ok(())
        }

        async fn key_down(
            &self,
            instance: &Instance,
            _: &PowerProfileSettings,
        ) -> OpenActionResult<()> {
            self.pressed(&instance.instance_id, Instant::now());
            Ok(())
        }

        async fn key_up(
            &self,
            instance: &Instance,
            _: &PowerProfileSettings,
        ) -> OpenActionResult<()> {
            self.released(&Control::of(instance), Instant::now());
            Ok(())
        }

        async fn dial_rotate(
            &self,
            instance: &Instance,
            _: &PowerProfileSettings,
            ticks: i16,
            _pressed: bool,
        ) -> OpenActionResult<()> {
            self.request(&Control::of(instance), Request::Step(ticks));
            Ok(())
        }

        async fn dial_up(
            &self,
            instance: &Instance,
            _: &PowerProfileSettings,
        ) -> OpenActionResult<()> {
            self.request(&Control::of(instance), Request::Reset);
            Ok(())
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::power::decision::{Hold, LONG_PRESS, Profile};
        use crate::power::format::feedback_for;
        use crate::power::hub::HubConfig;
        use crate::power::test_support::recording_renderer;
        use crate::render::power::PowerFrame;
        use crate::ui::fake::FakeUi;
        use serde_json::json;
        use std::time::Duration;

        const TEMPERATURE: &str = "42 °C";
        const WITHIN: Duration = Duration::from_secs(3);

        fn telemetry() -> Arc<Telemetry> {
            let telemetry = Arc::new(Telemetry::default());
            telemetry.record(Some(TEMPERATURE.to_string()));
            telemetry
        }

        fn known(profile: Profile) -> Snapshot {
            Snapshot {
                state: ProfileState::Known(profile),
                conditions: Conditions::default(),
                available: Available::ALL,
            }
        }

        /// What `FakeUi` records for `frame` on `id`.
        fn shown(id: &str, frame: &PowerFrame) -> String {
            match frame {
                PowerFrame::Key { title, .. } => format!("power {id} key {title}"),
                PowerFrame::Strip(payload) => format!("power {id} strip {payload}"),
            }
        }

        fn strip(id: &str, payload: serde_json::Value) -> String {
            shown(id, &PowerFrame::Strip(payload))
        }

        /// A renderer drawing to the instances in `tracked`, with the CPU
        /// at [`TEMPERATURE`].
        fn renderer(tracked: &[Control]) -> (UiRenderer, Arc<FakeUi>, Arc<Telemetry>) {
            let instances = Arc::new(Instances::new());
            for control in tracked {
                instances.insert(control, &());
            }
            let ui = Arc::new(FakeUi::default());
            let telemetry = telemetry();
            let renderer = UiRenderer::new(ui.clone(), instances, telemetry.clone());
            (renderer, ui, telemetry)
        }

        /// The action on a hub that never connects to a provider.
        fn unconnected_action() -> (PowerProfileAction, ProfileHub, Arc<FakeUi>) {
            let instances = Arc::new(Instances::new());
            let (renderer, _rendered) = recording_renderer(instances.clone());
            let config = HubConfig {
                retry_interval: Duration::from_secs(5),
                pending_ttl: Duration::from_secs(3),
            };
            let hub = ProfileHub::new(renderer, Vec::new(), config);
            let ui = Arc::new(FakeUi::default());
            let action = PowerProfileAction::new(hub.clone(), ui.clone(), instances, telemetry());
            (action, hub, ui)
        }

        /// Waits until `ui` has shown `n` alerts.
        async fn alerts(ui: &FakeUi, n: usize) {
            tokio::time::timeout(WITHIN, async {
                while ui.alerts() < n {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .unwrap_or_else(|_| panic!("{n} alerts not shown: {:?}", ui.events()));
        }

        #[tokio::test]
        async fn render_draws_a_keys_glyph_and_name_and_a_dials_strip() {
            let (renderer, ui, _) = renderer(&[Control::key("key"), Control::dial("dial")]);
            let snapshot = known(Profile::Performance);
            renderer.render(&snapshot).await;
            let mut events = ui.events();
            events.sort();
            let feedback = feedback_for(&snapshot, Some(TEMPERATURE));
            assert_eq!(feedback["status"], TEMPERATURE);
            assert_eq!(
                events,
                [
                    strip("dial", feedback),
                    "power key key Performance".to_string()
                ]
            );
        }

        #[tokio::test]
        async fn a_new_reading_redraws_only_the_dials_status_line() {
            let (renderer, ui, telemetry) = renderer(&[Control::key("key"), Control::dial("dial")]);
            // Until the hub's first render the provider counts as
            // unavailable, and a dimmed dial shows no temperature.
            renderer.telemetry_changed().await;
            assert_eq!(ui.events(), [strip("dial", json!({ "status": "" }))]);

            renderer.render(&known(Profile::Balanced)).await;
            ui.clear();
            telemetry.record(Some("43 °C".into()));
            renderer.telemetry_changed().await;
            assert_eq!(ui.events(), [strip("dial", json!({ "status": "43 °C" }))]);
        }

        #[tokio::test]
        async fn a_new_reading_never_covers_a_hold_rendered_before_it() {
            let (renderer, ui, _) = renderer(&[Control::dial("dial")]);
            let mut held = known(Profile::Performance);
            held.conditions.holds = vec![Hold {
                application_id: "gamemode".into(),
                profile: "performance".into(),
                reason: String::new(),
            }];
            renderer.render(&held).await;
            ui.clear();
            renderer.telemetry_changed().await;
            assert_eq!(
                ui.events(),
                [strip("dial", json!({ "status": "Held by gamemode" }))]
            );
        }

        #[tokio::test]
        async fn an_appearing_instance_is_tracked_and_drawn_with_what_the_hub_shows() {
            let (action, hub, ui) = unconnected_action();
            let (key, dial) = (Control::key("key"), Control::dial("dial"));
            action.appear(&dial).await;
            action.appear(&key).await;
            let mut ids: Vec<String> = action
                .shared
                .instances
                .snapshot()
                .into_iter()
                .map(|(c, ())| c.id)
                .collect();
            ids.sort();
            assert_eq!(ids, ["dial", "key"]);
            let snapshot = hub.snapshot();
            assert_eq!(snapshot.state, ProfileState::Unavailable);
            assert_eq!(
                ui.events(),
                [
                    strip("dial", feedback_for(&snapshot, Some(TEMPERATURE))),
                    "power key key Unavailable".to_string()
                ]
            );

            action.disappear("dial");
            assert!(!action.shared.instances.contains("dial"));
            assert!(action.shared.instances.contains("key"));
        }

        #[tokio::test]
        async fn without_a_provider_every_gesture_alerts_the_instance() {
            let (action, _hub, ui) = unconnected_action();
            let (key, dial) = (Control::key("key"), Control::dial("dial"));
            action.request(&dial, Request::Step(1));
            action.request(&dial, Request::Reset);
            alerts(&ui, 2).await;
            assert_eq!(ui.events(), ["alert dial", "alert dial"]);
            ui.clear();
            let now = Instant::now();
            action.pressed("key", now);
            action.released(&key, now);
            // A release without a key-down still counts as a press.
            action.released(&key, now);
            alerts(&ui, 2).await;
            assert_eq!(ui.events(), ["alert key", "alert key"]);
        }

        #[tokio::test]
        async fn a_hidden_key_forgets_its_key_down() {
            let (action, _hub, _ui) = unconnected_action();
            let now = Instant::now();
            action.pressed("key", now - LONG_PRESS * 2);
            action.disappear("key");
            assert!(action.key_downs().is_empty());
        }

        /// A gesture never waits for D-Bus: the handler only queues it.
        #[tokio::test]
        async fn a_gesture_returns_before_the_request_is_handled() {
            let (action, _hub, ui) = unconnected_action();
            action.request(&Control::dial("dial"), Request::Step(1));
            assert_eq!(ui.alerts(), 0, "handled on the caller's task");
            alerts(&ui, 1).await;
        }
    }
}

/// The action where there are no power profiles: every control says
/// "Linux only" and gestures do nothing. Built on every platform so the
/// Linux tests cover it; registered only off Linux.
#[cfg_attr(target_os = "linux", allow(dead_code))]
mod unsupported {
    use super::*;

    #[derive(Clone)]
    pub struct UnsupportedPowerProfile {
        ui: Arc<dyn Ui>,
    }

    impl UnsupportedPowerProfile {
        pub fn start(ui: Arc<dyn Ui>) -> Self {
            Self { ui }
        }

        pub async fn appear(&self, control: &Control) {
            self.ui.forget(&control.id);
            self.ui
                .show_power(control, &frames::linux_only(control.controller))
                .await;
        }
    }

    #[async_trait]
    impl Action for UnsupportedPowerProfile {
        const UUID: &'static str = UUID;
        type Settings = PowerProfileSettings;

        async fn will_appear(
            &self,
            instance: &Instance,
            _: &PowerProfileSettings,
        ) -> OpenActionResult<()> {
            self.appear(&Control::of(instance)).await;
            Ok(())
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::ui::fake::FakeUi;

        #[tokio::test]
        async fn every_control_says_linux_only() {
            let ui = Arc::new(FakeUi::default());
            let action = UnsupportedPowerProfile::start(ui.clone());
            action.appear(&Control::key("k")).await;
            action.appear(&Control::dial("d")).await;
            assert_eq!(
                ui.events(),
                [
                    "power k key ".to_string(),
                    format!(
                        "power d strip {}",
                        serde_json::json!({"name": "Power Profile", "status": "Linux only"})
                    )
                ]
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest_entry() -> serde_json::Value {
        let manifest: serde_json::Value =
            serde_json::from_str(include_str!("../../assets/manifest.json")).unwrap();
        manifest["Actions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["UUID"] == UUID)
            .cloned()
            .expect("the manifest lists the Power Profile action")
    }

    #[test]
    fn the_action_is_offered_on_dials_and_keys_with_its_layout() {
        let entry = manifest_entry();
        assert_eq!(
            entry["Controllers"],
            serde_json::json!(["Encoder", "Keypad"])
        );
        assert_eq!(entry["Encoder"]["layout"], "layouts/power-profile.json");
        assert!(
            entry["Tooltip"].as_str().unwrap().contains("Linux only"),
            "{entry}"
        );
    }

    #[test]
    fn layout_id_belongs_to_this_plugin() {
        let layout: serde_json::Value =
            serde_json::from_str(include_str!("../../assets/layouts/power-profile.json")).unwrap();
        let (plugin_uuid, _action) = UUID.rsplit_once('.').unwrap();
        let layout_id = layout["id"].as_str().unwrap();
        assert!(
            layout_id.starts_with(&format!("{plugin_uuid}.")),
            "{layout_id}"
        );
    }

    /// OpenDeck sends `"settings": {}` with every event; openaction logs an
    /// ERROR for every event whose settings fail to deserialize.
    #[test]
    fn settings_accept_what_opendeck_sends() {
        for sent in [serde_json::json!({}), serde_json::json!({"unexpected": 1})] {
            serde_json::from_value::<PowerProfileSettings>(sent.clone())
                .unwrap_or_else(|e| panic!("settings {sent} rejected: {e}"));
        }
    }
}
