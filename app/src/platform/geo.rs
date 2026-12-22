//! Where this PC is: Windows' location service (GPS, Wi-Fi), else a rough
//! guess from the public IP address. Blocking: call it on a worker thread.

use std::time::Duration;

/// Coordinates from Windows' location service. `None` when location is off
/// for desktop apps, or no fix comes within a few seconds.
pub fn device_coords() -> Option<(f64, f64)> {
    use windows::Devices::Geolocation::{GeolocationAccessStatus, Geolocator};
    use windows::Foundation::TimeSpan;

    let access = Geolocator::RequestAccessAsync().ok()?.join().ok()?;
    if access != GeolocationAccessStatus::Allowed {
        return None;
    }
    let locator = Geolocator::new().ok()?;
    // TimeSpan counts 100 ns: a fix up to 10 minutes old will do, wait 10 s at most.
    let max_age = TimeSpan { duration: 10 * 60 * 10_000_000 };
    let timeout = TimeSpan { duration: 10 * 10_000_000 };
    let pos = locator.GetGeopositionAsyncWithAgeAndTimeout(max_age, timeout).ok()?.join().ok()?;
    let p = pos.Coordinate().ok()?.Point().ok()?.Position().ok()?;
    Some((p.Latitude, p.Longitude))
}

/// A city-level guess from the public IP address (ipinfo.io, no key).
pub fn network_coords() -> Option<(f64, f64)> {
    let json = crate::platform::http::get_json("https://ipinfo.io/json", &[], Duration::from_secs(8)).ok()?;
    let (lat, lon) = json["loc"].as_str()?.split_once(',')?;
    Some((lat.trim().parse().ok()?, lon.trim().parse().ok()?))
}
