//! Power profiles (Linux only): the Power Profile action's logic, ported
//! from the separate opendeck-power-profile plugin.
//!
//! - `decision`: pure rules (profiles, stepping, what a gesture asks for).
//! - `format`, `icons`: what a key and a touch strip show.
//! - `dbus`: the only code that talks to the `PowerProfiles` interface on
//!   the system bus (power-profiles-daemon or tuned-ppd).
//! - `hub`: owns the client and the watch loop that keeps the dial in sync.
//! - `cooling`: switches OpenLinkHub's fans with the profile, best effort.
//! - `telemetry`: the CPU temperature on the strip's status line.
//!
//! The tests run a private `dbus-daemon` (`crate::test_bus`) with a fake
//! provider (`test_support`), never the real system bus.

pub mod cooling;
pub mod dbus;
#[cfg(test)]
mod dbus_tests;
pub mod decision;
pub mod format;
pub mod hub;
pub mod icons;
pub mod telemetry;
#[cfg(test)]
pub mod test_support;

use std::sync::Arc;
use std::time::Duration;

use cooling::{CoolingSync, OPENLINKHUB_ADDR, OpenLinkHub, REQUEST_TIMEOUT};
use hub::{Connector, HubConfig, ProfileHub, Renderer};
use telemetry::{HWMON_ROOT, POLL_INTERVAL, Telemetry, TelemetrySink};

use crate::actions::Instances;

/// How long to wait before reconnecting after the provider is lost or a
/// connect attempt fails.
const RETRY_INTERVAL: Duration = Duration::from_secs(5);

/// How long an unconfirmed dial request stays the base the next rotation
/// steps from. Well above tuned-ppd's confirmation round trip (one signal),
/// short enough that a provider that never announces a Set doesn't leave the
/// dial stepping from a profile that isn't active for long.
const PENDING_TTL: Duration = Duration::from_secs(3);

/// Bounds every D-Bus method call, so a provider that is alive but stuck
/// (in polkit, say) cannot hold a request - and every request queued behind
/// it - forever. Long enough for D-Bus to activate a stopped provider on
/// connect, which goes through the same connection.
const METHOD_TIMEOUT: Duration = Duration::from_secs(10);

/// Starts the production side: the cooling sync, the temperature poller
/// (reading only while `instances` has something on screen) and the hub's
/// supervised watch loop on the system bus. Returns the hub.
pub fn start<R>(
    renderer: Arc<R>,
    instances: Arc<Instances<()>>,
    telemetry: Arc<Telemetry>,
) -> ProfileHub
where
    R: Renderer + TelemetrySink,
{
    // Switches OpenLinkHub's fan channels along with the profile, when it runs.
    let cooling = CoolingSync::start(OpenLinkHub::new(OPENLINKHUB_ADDR, REQUEST_TIMEOUT));
    // The CPU temperature on the status line, read only while an instance
    // is on screen. Its own task: a sensor problem never reaches the profile.
    tokio::spawn(telemetry::poll(
        move || !instances.is_empty(),
        telemetry,
        renderer.clone(),
        || telemetry::read_cpu_temperature(std::path::Path::new(HWMON_ROOT)),
        POLL_INTERVAL,
    ));
    let hub = ProfileHub::new(
        renderer,
        vec![Arc::new(cooling)],
        HubConfig {
            retry_interval: RETRY_INTERVAL,
            pending_ttl: PENDING_TTL,
        },
    );
    tokio::spawn(hub.clone().run_supervised(system_bus()));
    hub
}

/// Opens a fresh system-bus connection per (re)connect, every method call
/// bounded by `METHOD_TIMEOUT`.
fn system_bus() -> Connector {
    Arc::new(|| {
        Box::pin(async {
            zbus::connection::Builder::system()
                .method_timeout(METHOD_TIMEOUT)
                .build()
                .await
        })
    })
}
